pub fn sanitize_message(content: &str) -> String {
    content
        .chars()
        .filter(|&c| !matches!(c, '\x00'..='\x08' | '\x0B' | '\x0C' | '\x0E'..='\x1F' | '\x7F'))
        .collect::<String>()
}
