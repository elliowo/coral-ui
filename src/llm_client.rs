use std::path::Path as PathExt;
use std::time::Instant;

use axum::response::sse::Event;
use futures_util::stream::{Stream, StreamExt};
use serde_json::Value;

use crate::data_structures::{AppState, ChatRequest, Message, ModelData, OpenAIRequest, TokenEvent};
use crate::sessions;

const DEFAULT_CONTEXT_SIZE: u32 = 4096;
const MODELS_CACHE_TTL_SECS: u64 = 300;

pub fn extract_model_info(model_id: &str, meta: &Option<Value>) -> (String, u32) {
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

pub async fn get_models_cached(state: &AppState) -> Result<Vec<ModelData>, String> {
    {
        let cache = state.models_cache.lock().unwrap();
        if let Some((models, cached_at)) = cache.as_ref() {
            if cached_at.elapsed().as_secs() < MODELS_CACHE_TTL_SECS {
                return Ok(models.clone());
            }
        }
    }

    let client = reqwest::Client::new();
    let response = client.get(&format!("{}/v1/models", state.api_url))
        .send()
        .await
        .map_err(|e| format!("Failed to connect to LLM server: {}", e))?;

    if !response.status().is_success() {
        return Err("Failed to fetch models".to_string());
    }

    let model_list: crate::data_structures::ModelListResponse = response.json()
        .await
        .map_err(|e| format!("Failed to parse model response: {}", e))?;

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

pub fn process_llm_stream(
    state: AppState,
    session_id: String,
    request: ChatRequest,
    openai_request: OpenAIRequest,
    context_used: u32,
    updated_title: Option<String>,
) -> impl Stream<Item = Result<Event, axum::Error>> {
    async_stream::try_stream! {
        let mut assistant_response = String::new();
        let mut token_count = 0;
        let start_time = Instant::now();
        let mut last_token_time = start_time;
        let mut tokens_per_second = 0.0;

        {
            let mut stats = state.stats.lock().unwrap();
            stats.total_requests += 1;
            stats.context_window_used = context_used;
        }

        yield Event::default()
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
            yield Event::default()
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
                    
                    yield Event::default()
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
                
                if let Ok(json_data) = serde_json::from_str::<Value>(data) {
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
                        
                        yield Event::default()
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
    
    {
        let mut stats = state.stats.lock().unwrap();
        stats.total_tokens += token_count;
        stats.last_request_tokens_per_second = tokens_per_second;
        stats.context_window_used = context_used + token_count;
    }
}
