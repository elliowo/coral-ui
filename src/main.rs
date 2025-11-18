use std::{
    collections::HashMap,
    fs,
    net::SocketAddr,
    path::Path as PathExt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    extract::{Path, State},
    response::{Html, Json, Sse},
    routing::{get, post},
    Router,
};
use futures_util::stream::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tower_http::services::ServeDir;
use uuid::Uuid;

// Constants
const DEFAULT_API_URL: &str = "http://localhost:8080";
const DEFAULT_PORT: u16 = 3000;
const DEFAULT_CONTEXT_SIZE: u32 = 4096;
const TITLE_MAX_LENGTH: usize = 30;
const KEEP_ALIVE_INTERVAL_SECS: u64 = 5;
const MODELS_CACHE_TTL_SECS: u64 = 300; // Cache models for 5 minutes

// Application State
#[derive(Clone)]
struct AppState {
    api_url: String,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    stats: Arc<Mutex<Stats>>,
    models_cache: Arc<Mutex<Option<(Vec<ModelData>, Instant)>>>,
}

// Data Models
#[derive(Serialize, Default, Clone)]
struct Stats {
    total_tokens: u32,
    total_requests: u32,
    current_model: String,
    last_request_tokens_per_second: f32,
    context_window_size: u32,
    context_window_used: u32,
}

#[derive(Serialize, Deserialize, Clone)]
struct Session {
    id: String,
    title: String,
    messages: Vec<Message>,
    created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Message {
    role: String,
    content: String,
    timestamp: chrono::DateTime<chrono::Utc>,
    token_count: Option<u32>,
}

#[derive(Deserialize, Clone)]
struct ChatRequest {
    message: String,
    session_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct OpenAIRequest {
    model: String,
    messages: Vec<OpenAIMessage>,
    stream: bool,
}

#[derive(Serialize, Deserialize, Clone)]
struct OpenAIMessage {
    role: String,
    content: String,
}

#[derive(Serialize, Clone)]
struct TokenEvent {
    token: String,
    session_id: String,
    done: bool,
    token_count: Option<u32>,
    tokens_per_second: Option<f32>,
    context_used: Option<u32>,
    title: Option<String>,
}

#[derive(Deserialize, Serialize, Clone)]
struct ModelListResponse {
    object: String,
    data: Vec<ModelData>,
}

#[derive(Deserialize, Serialize, Clone)]
struct ModelData {
    id: String,
    object: String,
    created: u64,
    owned_by: String,
    #[serde(default, rename = "meta")]
    meta: Option<serde_json::Value>,
}

// Model Management Module
mod models {
    use super::*;
    
    pub fn extract_model_info(model_id: &str, meta: &Option<serde_json::Value>) -> (String, u32) {
        let path = PathExt::new(model_id);
        let clean_name = path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(model_id)
            .to_string();

        let context_size = meta
            .as_ref()
            .and_then(|m| m.get("n_ctx_train"))
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .unwrap_or(DEFAULT_CONTEXT_SIZE);

        (clean_name, context_size)
    }

    // Fetch models with caching to avoid unnecessary API calls
    pub async fn get_models_cached(state: &AppState) -> Result<Vec<ModelData>, String> {
        // Check cache first
        {
            let cache = state.models_cache.lock().unwrap();
            if let Some((models, cached_at)) = cache.as_ref() {
                if cached_at.elapsed().as_secs() < MODELS_CACHE_TTL_SECS {
                    return Ok(models.clone());
                }
            }
        }

        // Cache miss or expired, fetch from API
        let client = reqwest::Client::new();
        let response = client.get(&format!("{}/v1/models", state.api_url))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to LLM server: {}", e))?;

        if !response.status().is_success() {
            return Err("Failed to fetch models".to_string());
        }

        let model_list: ModelListResponse = response.json()
            .await
            .map_err(|e| format!("Failed to parse model response: {}", e))?;

        // Update cache
        {
            let mut cache = state.models_cache.lock().unwrap();
            *cache = Some((model_list.data.clone(), Instant::now()));
        }

        Ok(model_list.data)
    }

    pub async fn get_available_model(state: &AppState) -> (String, u32) {
        match get_models_cached(state).await {
            Ok(models) => {
                if let Some(model) = models.first() {
                    let (clean_name, context_length) = extract_model_info(&model.id, &model.meta);
                    
                    // Update the context window size in the stats
                    {
                        let mut stats = state.stats.lock().unwrap();
                        stats.context_window_size = context_length;
                    }
                    return (clean_name, context_length);
                }
            }
            Err(_) => {}
        }
        ("unknown".to_string(), DEFAULT_CONTEXT_SIZE)
    }

    pub async fn get_model_info_by_name(state: &AppState, model_name: &str) -> Option<(String, u32)> {
        match get_models_cached(state).await {
            Ok(models) => {
                for model in models {
                    let (clean_name, context_length) = extract_model_info(&model.id, &model.meta);
                    if clean_name == model_name || model.id.contains(model_name) {
                        return Some((clean_name, context_length));
                    }
                }
            }
            Err(_) => {}
        }
        None
    }
}

// Session Management Module
mod sessions {
    use super::*;
    
    pub fn create_new_session(state: &AppState) -> String {
        let session_id = Uuid::new_v4().to_string();
        state.sessions.lock().unwrap().insert(
            session_id.clone(),
            Session {
                id: session_id.clone(),
                title: "New Chat".to_string(),
                messages: vec![],
                created_at: chrono::Utc::now(),
            },
        );
        session_id
    }

    pub fn fetch_session_messages(state: &AppState, session_id: &str) -> Vec<Message> {
        state.sessions.lock().unwrap()
            .get(session_id)
            .map(|session| session.messages.clone())
            .unwrap_or_default()
    }

    pub fn add_message_to_session(state: &AppState, session_id: &str, message: Message) {
        if let Some(session) = state.sessions.lock().unwrap().get_mut(session_id) {
            session.messages.push(message);
        }
    }

    pub fn update_session_title(state: &AppState, session_id: &str, message: &str) -> Option<String> {
        if let Some(session) = state.sessions.lock().unwrap().get_mut(session_id) {
            let cleaned_message = message
                .lines()
                .next()
                .unwrap_or("")
                .trim();
                
            let new_title = if cleaned_message.len() > TITLE_MAX_LENGTH {
                format!("{}...", &cleaned_message[..TITLE_MAX_LENGTH])
            } else {
                cleaned_message.to_string()
            };
            
            session.title = new_title.clone();
            return Some(new_title);
        }
        None
    }

    pub fn calculate_context_usage(messages: &[Message]) -> u32 {
        (messages.iter().map(|msg| msg.content.len()).sum::<usize>() / 4) as u32
    }
}

// Route Handlers
async fn index() -> Html<String> {
    Html(fs::read_to_string("templates/index.html").unwrap_or_else(|_| {
        "<h1>Error loading template</h1>".to_string()
    }))
}

async fn create_session(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "session_id": sessions::create_new_session(&state) }))
}

async fn get_sessions(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ 
        "sessions": state.sessions.lock().unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>() 
    }))
}

async fn get_session_messages_handler(
    State(state): State<AppState>,
    Path(session_id): Path<String>,
) -> Json<Vec<Message>> {
    Json(sessions::fetch_session_messages(&state, &session_id))
}

async fn get_stats(State(state): State<AppState>) -> Json<Stats> {
    Json((*state.stats.lock().unwrap()).clone())
}

async fn get_models(State(state): State<AppState>) -> Json<serde_json::Value> {
    match models::get_models_cached(&state).await {
        Ok(models) => {
            let processed_models: Vec<serde_json::Value> = models.into_iter().map(|model| {
                let (clean_name, context_size) = models::extract_model_info(&model.id, &model.meta);
                serde_json::json!({
                    "id": clean_name,
                    "object": model.object,
                    "created": model.created,
                    "owned_by": model.owned_by,
                    "context_length": context_size
                })
            }).collect();
            Json(serde_json::json!({ "models": processed_models }))
        }
        Err(_) => Json(serde_json::json!({ "error": "Failed to fetch models" })),
    }
}

// Main Chat Logic
async fn handle_chat(
    State(state): State<AppState>,
    Json(request): Json<ChatRequest>,
) -> Sse<impl Stream<Item = Result<axum::response::sse::Event, axum::Error>>> {
    let session_id = request.session_id.clone().unwrap_or_else(|| sessions::create_new_session(&state));

    // Add user message to session
    sessions::add_message_to_session(&state, &session_id, Message {
        role: "user".to_string(),
        content: request.message.clone(),
        timestamp: chrono::Utc::now(),
        token_count: None,
    });

    // Update session title with the latest user message
    let updated_title = sessions::update_session_title(&state, &session_id, &request.message);

    // Prepare OpenAI request
    let session_messages = sessions::fetch_session_messages(&state, &session_id);
    let context_used = sessions::calculate_context_usage(&session_messages);
    let (model_name, _) = models::get_available_model(&state).await;
    
    let openai_request = OpenAIRequest {
        model: model_name,
        messages: session_messages.iter().map(|msg| OpenAIMessage {
            role: msg.role.clone(),
            content: msg.content.clone(),
        }).collect(),
        stream: true,
    };

    // Process the streaming response
    let stream = process_llm_stream(
        state.clone(),
        session_id.clone(),
        request.clone(),
        openai_request,
        context_used,
        updated_title,
    );

    Sse::new(stream)
        .keep_alive(axum::response::sse::KeepAlive::new()
            .interval(Duration::from_secs(KEEP_ALIVE_INTERVAL_SECS))
            .text("keep-alive-text"))
}

// Streaming Response Processing
fn process_llm_stream(
    state: AppState,
    session_id: String,
    request: ChatRequest,
    openai_request: OpenAIRequest,
    context_used: u32,
    updated_title: Option<String>,
) -> impl Stream<Item = Result<axum::response::sse::Event, axum::Error>> {
    async_stream::try_stream! {
        let mut assistant_response = String::new();
        let mut token_count = 0;
        let start_time = Instant::now();
        let mut last_token_time = start_time;
        let mut tokens_per_second = 0.0;

        // Update stats once at the beginning
        {
            let mut stats = state.stats.lock().unwrap();
            stats.total_requests += 1;
            stats.context_window_used = context_used;
        }

        // Send the first event immediately with the updated title
        yield axum::response::sse::Event::default()
            .json_data(&TokenEvent {
                token: "".to_string(),
                session_id: session_id.clone(),
                done: false,
                token_count: None,
                tokens_per_second: None,
                context_used: Some(context_used),
                title: updated_title,
            })
            .map_err(axum::Error::new)?;

        let client = reqwest::Client::new();
        let response = client
            .post(format!("{}/v1/chat/completions", state.api_url))
            .header("Content-Type", "application/json")
            .json(&openai_request)
            .send()
            .await
            .map_err(|e| axum::Error::new(format!("Failed to connect to LLM server: {}", e)))?;

        if !response.status().is_success() {
            yield axum::response::sse::Event::default()
                .json_data(&TokenEvent {
                    token: format!("LLM server returned error: {}", response.status()),
                    session_id: session_id.clone(),
                    done: true,
                    token_count: None,
                    tokens_per_second: None,
                    context_used: None,
                    title: None,
                })
                .map_err(axum::Error::new)?;
            return;
        }

        // Process response stream
        let mut stream = response.bytes_stream();
        
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| axum::Error::new(format!("Stream error: {}", e)))?;
            let chunk_str = String::from_utf8_lossy(&bytes);
            
            for line in chunk_str.lines() {
                if !line.starts_with("data: ") {
                    continue;
                }
                
                let data = &line[6..];
                
                if data.trim() == "[DONE]" {
                    finalize_response(
                        &state,
                        &session_id,
                        &request,
                        assistant_response.clone(),
                        token_count,
                        tokens_per_second,
                        context_used,
                    ).await;
                    
                    yield axum::response::sse::Event::default()
                        .json_data(&TokenEvent {
                            token: "".to_string(),
                            session_id: session_id.clone(),
                            done: true,
                            token_count: Some(token_count),
                            tokens_per_second: Some(tokens_per_second),
                            context_used: Some(context_used + token_count),
                            title: None,
                        })
                        .map_err(axum::Error::new)?;
                    break;
                }
                
                if let Ok(json_data) = serde_json::from_str::<serde_json::Value>(data) {
                    // Update model info if needed (but don't make API calls)
                    if let Some(model_from_response) = json_data["model"].as_str() {
                        let mut stats = state.stats.lock().unwrap();
                        if stats.current_model.is_empty() {
                            stats.current_model = model_from_response.to_string();
                        }
                    }
                    
                    if let Some(content) = json_data["choices"][0]["delta"]["content"].as_str() {
                        assistant_response.push_str(content);
                        token_count += 1;
                        
                        let now = Instant::now();
                        let elapsed = now.duration_since(last_token_time).as_secs_f32();
                        if elapsed > 0.0 {
                            tokens_per_second = 1.0 / elapsed;
                        }
                        last_token_time = now;
                        
                        yield axum::response::sse::Event::default()
                            .json_data(&TokenEvent {
                                token: content.to_string(),
                                session_id: session_id.clone(),
                                done: false,
                                token_count: Some(token_count),
                                tokens_per_second: Some(tokens_per_second),
                                context_used: Some(context_used + token_count),
                                title: None,
                            })
                            .map_err(axum::Error::new)?;
                    }
                }
            }
        }
    }
}

async fn finalize_response(
    state: &AppState,
    session_id: &str,
    _request: &ChatRequest,
    assistant_response: String,
    token_count: u32,
    tokens_per_second: f32,
    context_used: u32,
) {
    if !assistant_response.is_empty() {
        sessions::add_message_to_session(state, session_id, Message {
            role: "assistant".to_string(),
            content: assistant_response,
            timestamp: chrono::Utc::now(),
            token_count: Some(token_count),
        });
    }
    
    // Update stats once at the end
    {
        let mut stats = state.stats.lock().unwrap();
        stats.total_tokens += token_count;
        stats.last_request_tokens_per_second = tokens_per_second;
        stats.context_window_used = context_used + token_count;
    }
}

// Main Function
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing_subscriber::fmt::init();

    let api_url = DEFAULT_API_URL.to_string();
    
    // Create initial state
    let app_state = AppState {
        api_url: api_url.clone(),
        sessions: Arc::new(Mutex::new(HashMap::new())),
        stats: Arc::new(Mutex::new(Stats::default())),
        models_cache: Arc::new(Mutex::new(None)),
    };
    
    // Get initial model info
    let (model_name, context_size) = models::get_available_model(&app_state).await;
    
    // Update stats with model info
    {
        let mut stats = app_state.stats.lock().unwrap();
        stats.current_model = model_name;
        stats.context_window_size = context_size;
    }

    let app = Router::new()
        .route("/", get(index))
        .route("/chat", post(handle_chat))
        .route("/sessions/new", post(create_session))
        .route("/sessions", get(get_sessions))
        .route("/sessions/:session_id/messages", get(get_session_messages_handler))
        .route("/stats", get(get_stats))
        .route("/models", get(get_models))
        .with_state(app_state)
        .fallback_service(ServeDir::new("templates"));

    let addr = SocketAddr::from(([0, 0, 0, 0], DEFAULT_PORT));
    let listener = TcpListener::bind(addr).await?;
    
    println!("Starting web UI on http://0.0.0.0:{}", DEFAULT_PORT);
    println!("Make sure llama.cpp server is running on {}", DEFAULT_API_URL);
    
    axum::serve(listener, app).await?;
    
    Ok(())
}
