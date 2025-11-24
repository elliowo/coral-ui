use std::net::SocketAddr;

use tokio::net::TcpListener;

mod handlers;
mod llm_client;
mod data_structures;
mod sessions;
mod helpers;

use data_structures::AppState;

const DEFAULT_API_URL: &str = "http://localhost:8080";
const DEFAULT_PORT: u16 = 3000;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    tracing_subscriber::fmt::init();

    let api_url = DEFAULT_API_URL.to_string();
    
    let app_state = AppState {
        api_url: api_url.clone(),
        sessions: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        stats: std::sync::Arc::new(std::sync::Mutex::new(data_structures::Stats::default())),
        models_cache: std::sync::Arc::new(std::sync::Mutex::new(None)),
    };
    
    let (model_name, context_size) = llm_client::get_available_model(&app_state).await;
    
    {
        let mut stats = app_state.stats.lock().unwrap();
        stats.current_model = model_name;
        stats.context_window_size = context_size;
    }

    let app = handlers::create_router(app_state);

    let addr = SocketAddr::from(([0, 0, 0, 0], DEFAULT_PORT));
    let listener = TcpListener::bind(addr).await?;
    
    println!("Starting web UI on http://0.0.0.0:{}", DEFAULT_PORT);
    println!("Make sure llama.cpp server is running on {}", DEFAULT_API_URL);
    
    axum::serve(listener, app).await?;
    
    Ok(())
}
