use std::fs;
use std::time::Duration;

use axum::{
    extract::{Path, State},
    response::{Html, Json, Sse},
    routing::{get, post},
    Router,
};
use futures_util::stream::Stream;

use crate::llm_client::process_llm_stream;
use crate::data_structures::{AppState, ChatRequest, Message, Stats};
use crate::sessions;
use crate::helpers::sanitize_message;

const KEEP_ALIVE_INTERVAL_SECS: u64 = 5;

pub fn create_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/chat", post(handle_chat))
        .route("/sessions/new", post(create_session))
        .route("/sessions", get(get_sessions))
        .route("/sessions/:session_id/messages", get(get_session_messages_handler))
        .route("/stats", get(get_stats))
        .route("/models", get(get_models))
        .with_state(state)
        .fallback_service(tower_http::services::ServeDir::new("templates"))
}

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
    match crate::llm_client::get_models_cached(&state).await {
        Ok(models) => {
            let processed_models: Vec<serde_json::Value> = models.into_iter().map(|model| {
                let (clean_name, context_size) = crate::llm_client::extract_model_info(&model.id, &model.meta);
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

async fn handle_chat(
    State(state): State<AppState>,
    Json(request): Json<ChatRequest>,
) -> Sse<impl Stream<Item = Result<axum::response::sse::Event, axum::Error>>> {
    let sanitized_message = sanitize_message(&request.message);
    
    let session_id = request.session_id.clone().unwrap_or_else(|| sessions::create_new_session(&state));

    sessions::add_message_to_session(&state, &session_id, Message {
        role: "user".to_string(),
        content: sanitized_message.clone(),
        timestamp: chrono::Utc::now(),
        token_count: None,
    });

    let updated_title = sessions::update_session_title(&state, &session_id, &sanitized_message);

    let session_messages = sessions::fetch_session_messages(&state, &session_id);
    let context_used = sessions::calculate_context_usage(&session_messages);
    let (model_name, _) = crate::llm_client::get_available_model(&state).await;
    
    let openai_request = crate::data_structures::OpenAIRequest {
        model: model_name,
        messages: session_messages.iter().map(|msg| crate::data_structures::OpenAIMessage {
            role: msg.role.clone(),
            content: msg.content.clone(),
        }).collect(),
        stream: true,
    };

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
