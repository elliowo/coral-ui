# coral-ui

A simple web UI for local language models.

## Quick Start

1. **Start your LLM server** (e.g., llama.cpp):
   ```bash
   ./server -m model.gguf --host 0.0.0.0 --port 8080
   ```

2. **Run Coral**:
   ```bash
   cargo run
   ```

3. **Open Browser**: Visit `http://localhost:3000`

## Features

- Real-time chat with streaming responses
- Session history
- Markdown support
- Syntax highlighting

## Requirements

- Rust
- Any OpenAI-compatible (default localhost:8080)
