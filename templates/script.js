const md = window.markdownit({
    html: true,
    linkify: true,
    typographer: true,
    breaks: true,
    highlight: (str, lang) => {
	if (lang && hljs.getLanguage(lang)) {
            try {
		const lines = str.split('\n');
		const lineNumbersHtml = lines.map((_, index) => `<span class="line-number">${index + 1}</span>`).join('');
		const highlightedCode = hljs.highlight(str, { language: lang, ignoreIllegals: true }).value;
		
		return `<pre class="hljs"><div class="code-container"><div class="line-numbers">${lineNumbersHtml}</div><code>${highlightedCode}</code></div></pre>`;
            } catch {}
	}
	
	// Also add line numbers for plain code blocks
	const lines = str.split('\n');
	const lineNumbersHtml = lines.map((_, index) => `<span class="line-number">${index + 1}</span>`).join('');
	const escapedCode = md.utils.escapeHtml(str);
	
	return `<pre class="hljs"><div class="code-container"><div class="line-numbers">${lineNumbersHtml}</div><code>${escapedCode}</code></div></pre>`;
    }
});

let currentSessionId = null;
let isLoading = false;
let abortController = null;
let currentTokenCount = 0;
let currentTokensPerSecond = 0;
let startTime = null;
let contextWindowSize = 0;

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => document.querySelectorAll(sel);
const messagesContainer = $('#messages');
const messageInput = $('#message-input');
const sendBtn = $('#send-btn');
const loadingIndicator = $('#loading');
const chatHistory = $('#chat-history');
const newChatBtn = $('#new-chat-btn');
const themeToggle = $('#theme-toggle-btn');
const toggleSidebarBtn = $('#toggle-sidebar-btn');
const sidebar = $('.sidebar');
const statsFooter = $('#stats-footer');
const currentModelElement = $('#current-model');
const tokenCountElement = $('#token-count');
const tokensPerSecondElement = $('#tokens-per-second');
const contextUsageElement = $('#context-usage');
const contextBarElement = $('#context-bar');

// events
sendBtn.addEventListener('click', sendMessage);
messageInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey) {
	e.preventDefault();
	sendMessage();
    }
});
newChatBtn.addEventListener('click', createNewChat);
themeToggle.addEventListener('click', toggleTheme);
toggleSidebarBtn.addEventListener('click', toggleSidebar);

// init
document.addEventListener('DOMContentLoaded', () => {
    loadChatHistory();
    loadStats();
    
    const isSidebarCollapsed = localStorage.getItem('sidebarCollapsed') === 'true';
    if (isSidebarCollapsed) {
	sidebar.classList.add('collapsed');
	toggleSidebarBtn.textContent = '<';
    }
    
    const savedTheme = localStorage.getItem('theme');
    if (savedTheme === 'light') document.documentElement.setAttribute('data-theme', 'light');
});

const updateStats = (tokenCount, tokensPerSecond, contextUsed) => {
    tokenCountElement && (tokenCountElement.textContent = tokenCount);
    tokensPerSecondElement && (tokensPerSecondElement.textContent = tokensPerSecond.toFixed(2) + ' t/s');
    updateContextUsage(contextUsed);
};

async function loadStats() {
    try {
        const response = await fetch('/stats');
        if (!response.ok) throw new Error(`HTTP error! status: ${response.status}`);

	const stats = await response.json();
        updateStatsDisplay(stats);
        contextWindowSize = stats.context_window_size || 4096;
	
        const contextUsed = stats.context_window_used || 0;
        updateContextUsage(contextUsed);
    } catch (error) {
        console.error('Error loading stats:', error);
        contextWindowSize = 4096;
    }
}

function updateStatsDisplay(stats) {
    currentModelElement && (currentModelElement.textContent = stats.current_model || 'Unknown');
    tokenCountElement && !isLoading && (tokenCountElement.textContent = stats.total_tokens || 0);
    tokensPerSecondElement && !isLoading && (tokensPerSecondElement.textContent = (stats.last_request_tokens_per_second || 0).toFixed(2));
}

function updateChatHistoryItemTitle(sessionId, newTitle) {
    const chatItems = document.querySelectorAll('.chat-history-item');
    for (const item of chatItems) {
	if (item.dataset.sessionId === sessionId) {
	    item.textContent = newTitle;
	    break;
	}
    }
}

function updateContextUsage(used) {
    if (!contextUsageElement) return;
    const total = contextWindowSize || 4096;
    const percentage = Math.min((used / total) * 100, 100);
    
    contextUsageElement.textContent = `${used}/${total} (${percentage.toFixed(1)}%)`;
    
    if (contextBarElement) {
        contextBarElement.style.width = `${percentage}%`;
        contextBarElement.className = `context-bar ${percentage > 90 ? 'critical' : percentage > 75 ? 'warning' : 'normal'}`;
    }
}

function createAssistantMessageElement() {
    const assistantMessageDiv = document.createElement('div');
    assistantMessageDiv.className = 'message assistant-message streaming';
    assistantMessageDiv.innerHTML = '<div class="content"></div>';
    return assistantMessageDiv;
}
function addCopyButtonToCodeBlock(pre) {
    const copyButton = document.createElement('button');
    copyButton.className = 'copy-button';
    copyButton.textContent = 'Copy';
    copyButton.title = 'Copy to clipboard';
    
    copyButton.addEventListener('click', () => {

	const codeElement = pre.querySelector('.code-container code');
	if (codeElement) {
            const code = codeElement.textContent;
            navigator.clipboard.writeText(code).then(() => {
		const originalText = copyButton.textContent;
		copyButton.textContent = 'Copied!';
		setTimeout(() => copyButton.textContent = originalText, 2000);
            });
	}
    });
    
    pre.style.position = 'relative';
    pre.appendChild(copyButton);
}

// Add a sanitize function
function sanitizeHtml(html) {
    const div = document.createElement('div');
    div.textContent = html;
    return div.innerHTML;
}

function addMessageToUI(content, sender) {
    const messageDiv = document.createElement('div');
    messageDiv.className = `message ${sender}-message`;
    
    try {
        const sanitizedContent = sanitizeHtml(content);
        const htmlContent = md.render(sanitizedContent);
        messageDiv.innerHTML = htmlContent;
        
        messageDiv.querySelectorAll('pre code').forEach(block => hljs.highlightElement(block));
        messageDiv.querySelectorAll('pre').forEach(pre => addCopyButtonToCodeBlock(pre));
    } catch (error) {
        console.error('Markdown parsing error:', error);
        messageDiv.textContent = content;
    }
    
    messagesContainer.appendChild(messageDiv);
    messagesContainer.scrollTop = messagesContainer.scrollHeight;
}

function setGenerating(isLoading) {
    loadingIndicator.classList.toggle('active', isLoading);
    sendBtn.disabled = isLoading;

    const cancelBtn = document.querySelector('.cancel-btn');

    if (isLoading && !cancelBtn) {
        const cancelBtn = document.createElement('button');
        cancelBtn.className = 'cancel-btn';
        cancelBtn.textContent = 'Cancel';
        cancelBtn.onclick = () => {
            if (abortController) {
                abortController.abort();
            }
            setGenerating(false);
        };

        loadingIndicator.appendChild(cancelBtn);
    } else if (!isLoading && cancelBtn) {
        cancelBtn.remove();
    }
}

function calculateContextUsage(messages) {
    const totalChars = messages.reduce((sum, msg) => sum + msg.content.length, 0);
    return Math.floor(totalChars / 4);
}

async function sendMessage() {
    const message = messageInput.value.trim();
    if (!message || isLoading) return;
    
    addMessageToUI(message, 'user');
    messageInput.value = '';
    setGenerating(true);
    abortController = new AbortController();

    try {
	const assistantMessageDiv = createAssistantMessageElement();
	messagesContainer.appendChild(assistantMessageDiv);
	const contentDiv = assistantMessageDiv.querySelector('.content');
	
	let fullResponse = '';
	let receivedSessionId = currentSessionId;
	currentTokenCount = 0;
	currentTokensPerSecond = 0;
	startTime = Date.now();

	const response = await fetch('/chat', {
	    method: 'POST',
	    headers: { 'Content-Type': 'application/json' },
	    body: JSON.stringify({ message, session_id: currentSessionId }),
	    signal: abortController.signal
	});

	if (!response.ok) throw new Error(`HTTP error! status: ${response.status}`);
	
	const reader = response.body.getReader();
	const decoder = new TextDecoder('utf-8');
	
	while (true) {
	    const { done, value } = await reader.read();
	    if (done) break;
	    
	    const lines = decoder.decode(value, { stream: true }).split('\n');
	    
	    for (const line of lines) {
		if (line.startsWith('data: ')) {
		    try {
			const dataStr = line.slice(6).trim();
			if (dataStr === '[DONE]') continue;
			
			const data = JSON.parse(dataStr);
			
			// Handle title update for all messages
			if (data.title) {
			    updateChatHistoryItemTitle(currentSessionId, data.title);
			}
			
			if (data.session_id && data.session_id !== receivedSessionId) {
			    receivedSessionId = data.session_id;
			    if (!currentSessionId) {
				currentSessionId = receivedSessionId;
			    }
			}
			
			data.token_count !== undefined && (currentTokenCount = data.token_count);
			data.tokens_per_second !== undefined && (currentTokensPerSecond = data.tokens_per_second);
			data.context_used !== undefined && updateStats(currentTokenCount, currentTokensPerSecond, data.context_used);
			
			if (data.token) {
			    fullResponse += data.token;
			    contentDiv.innerHTML = md.render(fullResponse);
			    contentDiv.querySelectorAll('pre code').forEach(block => hljs.highlightElement(block));
			    messagesContainer.scrollTop = messagesContainer.scrollHeight;
			}
			
			if (data.done) {
			    assistantMessageDiv.classList.remove('streaming');
			    assistantMessageDiv.querySelectorAll('pre').forEach(pre => addCopyButtonToCodeBlock(pre));
			    loadStats();
			}
		    } catch (e) {
			console.error('Error parsing SSE data:', e);
		    }
		}
	    }
	}
    } catch (error) {
	if (error.name !== 'AbortError') {
	    console.error('Error:', error);
	    const lastMessage = messagesContainer.lastChild;
	    if (lastMessage && lastMessage.classList.contains('streaming')) {
		lastMessage.innerHTML = '<div class="error">Error: Failed to get response</div>';
		lastMessage.classList.remove('streaming');
	    }
	}
    } finally {
	setGenerating(false);
	abortController = null;
    }
}
async function createNewChat() {
    try {
	messagesContainer.innerHTML = '';
	const response = await fetch('/sessions/new', { method: 'POST' });
	const data = await response.json();
	currentSessionId = data.session_id;
	loadChatHistory();
	updateContextUsage(0);
	messageInput.focus();
    } catch (error) {
	console.error('Error creating new chat:', error);
    }
}

async function loadChatHistory() {
    try {
	const response = await fetch('/sessions');
	const data = await response.json();
	
	chatHistory.innerHTML = '';
	data.sessions.forEach(session => {
	    const li = document.createElement('li');
	    li.className = 'chat-history-item';
	    li.textContent = session.title;
	    li.dataset.sessionId = session.id;
	    
	    if (session.id === currentSessionId) li.classList.add('active');
	    
	    li.addEventListener('click', () => loadSession(session.id));
	    chatHistory.appendChild(li);
	});
    } catch (error) {
	console.error('Error loading chat history:', error);
    }
}

async function loadSession(sessionId) {
    try {
	const response = await fetch(`/sessions/${sessionId}/messages`);
	if (!response.ok) throw new Error(`HTTP error! status: ${response.status}`);
	
	const messages = await response.json();
	messagesContainer.innerHTML = '';
	
	messages.forEach(message => addMessageToUI(message.content, message.role));
	
	currentSessionId = sessionId;
	document.querySelectorAll('.chat-history-item').forEach(item => {
	    item.classList.toggle('active', item.dataset.sessionId === sessionId);
	});
	
	const contextUsed = calculateContextUsage(messages);
	updateContextUsage(contextUsed);
	messageInput.focus();
    } catch (error) {
	console.error('Error loading session:', error);
	addMessageToUI('Error: Failed to load chat session', 'assistant');
    }
}

function toggleTheme() {
    const currentTheme = document.documentElement.getAttribute('data-theme');
    const newTheme = currentTheme === 'light' ? 'dark' : 'light';
    
    document.documentElement.setAttribute('data-theme', newTheme);
    localStorage.setItem('theme', newTheme);
    
    document.querySelectorAll('pre code').forEach(block => hljs.highlightElement(block));
}

function toggleSidebar() {
    sidebar.classList.toggle('collapsed');
    const isCollapsed = sidebar.classList.contains('collapsed');
    
    toggleSidebarBtn.textContent = isCollapsed ? '>' : '<';
    localStorage.setItem('sidebarCollapsed', isCollapsed);
    
    setTimeout(() => {
	window.dispatchEvent(new Event('resize'));
    }, 300);
}
