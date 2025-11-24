use uuid::Uuid;

use crate::data_structures::{AppState, Message, Session};

const TITLE_MAX_LENGTH: usize = 30;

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
    state
        .sessions
        .lock()
        .unwrap()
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
        let cleaned_message = message.lines().next().unwrap_or("").trim();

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
