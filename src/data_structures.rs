use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};

use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct AppState {
    pub api_url: String,
    pub sessions: Arc<Mutex<HashMap<String, Session>>>,
    pub stats: Arc<Mutex<Stats>>,
    pub models_cache: Arc<Mutex<Option<(Vec<ModelData>, Instant)>>>,
}

#[derive(Serialize, Default, Clone)]
pub struct Stats {
    pub total_tokens: u32,
    pub total_requests: u32,
    pub current_model: String,
    pub last_request_tokens_per_second: f32,
    pub context_window_size: u32,
    pub context_window_used: u32,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub messages: Vec<Message>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Message {
    pub role: String,
    pub content: String,
    pub timestamp: chrono::DateTime<chrono::Utc>,
    pub token_count: Option<u32>,
}

#[derive(Deserialize, Clone)]
pub struct ChatRequest {
    pub message: String,
    pub session_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct OpenAIRequest {
    pub model: String,
    pub messages: Vec<OpenAIMessage>,
    pub stream: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct OpenAIMessage {
    pub role: String,
    pub content: String,
}

#[derive(Serialize, Clone)]
pub struct TokenEvent {
    pub token: String,
    pub session_id: String,
    pub done: bool,
    pub token_count: Option<u32>,
    pub tokens_per_second: Option<f32>,
    pub context_used: Option<u32>,
    pub title: Option<String>,
}

#[derive(Deserialize, Serialize, Clone)]
pub struct ModelListResponse {
    pub object: String,
    pub data: Vec<ModelData>,
}

#[derive(Deserialize, Serialize, Clone)]
pub struct ModelData {
    pub id: String,
    pub object: String,
    pub created: u64,
    pub owned_by: String,
    #[serde(default, rename = "meta")]
    pub meta: Option<serde_json::Value>,
}
