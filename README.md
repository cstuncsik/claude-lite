# Claude Lite

A lightweight desktop client for Claude AI with local data persistence.

> ⚠️ **Note**: This is not a production-ready application. It's a vibe coding experiment and learning project.

<img width="1598" height="1008" alt="CleanShot 2025-10-17 at 09 49 51" src="https://github.com/user-attachments/assets/e1f046cb-de17-4de3-acf5-a9bd12142fe3" />

## Features

- 💬 Chat with Claude using a Claude subscription login or your own API key
- 🎭 Separate profiles (personas), each with its own account
- 📁 Organize chats into projects
- 💾 Local SQLite storage for all data
- 🌊 Real-time streaming responses
- 🎨 Clean, dark-mode interface
- ⚡ Fast and lightweight (built with Tauri + React)

## Prerequisites

- [Rust](https://rustup.rs/) (latest stable)
- [Node.js](https://nodejs.org/) (v18 or later)
- [pnpm](https://pnpm.io/) (v9 or later)
- [Claude Code CLI](https://code.claude.com/docs) (`claude` on your PATH, or set `CLAUDE_BIN`): the app runs it as its chat engine
- An [Anthropic API key](https://console.anthropic.com/) or a Claude subscription

## Setup

1. **Install dependencies**
   ```bash
   pnpm install
   ```

2. **Configure API Key**

   Copy `.env.example` to `.env` and add your Anthropic API key:
   ```bash
   cp .env.example .env
   ```

   Edit `.env`:
   ```
   ANTHROPIC_API_KEY=your_actual_api_key_here
   ```

3. **Run in development mode**
   ```bash
   pnpm tauri dev
   ```

## Profiles

Each profile has its own CLI config directory (login, sessions, settings) under the app data
directory, in `profiles/<name>`. For now a profile is picked per launch with environment variables:

| Variable | Meaning |
| --- | --- |
| `CLAUDE_LITE_PROFILE` | Profile name, default `default` |
| `CLAUDE_LITE_AUTH=subscription` | Ignore `ANTHROPIC_API_KEY` and use the profile's subscription login |

Without `ANTHROPIC_API_KEY` the profile uses its subscription login too. Log a profile in once
(macOS path shown):

```bash
CLAUDE_CONFIG_DIR="$HOME/Library/Application Support/com.csaba.claude-lite/profiles/private" claude auth login
```

Then start it:

```bash
CLAUDE_LITE_PROFILE=private CLAUDE_LITE_AUTH=subscription pnpm tauri dev
```

Subscription login is for your own use on your own machine. All profiles still share one chat
database, and a chat only continues under the profile that started it.

## Troubleshooting

If you encounter issues, see [TROUBLESHOOTING.md](TROUBLESHOOTING.md) for common problems and solutions.

## Building for Production

Build the application for your platform:

```bash
pnpm tauri build
```

The built application will be in `src-tauri/target/release/bundle/`.

### Platform-specific outputs:
- **macOS**: `.app` bundle in `bundle/macos/`
- **Windows**: `.exe` installer in `bundle/msi/`
- **Linux**: `.AppImage` or `.deb` in `bundle/appimage/` or `bundle/deb/`

## Usage

### Creating a Chat
1. Click "New Chat" to start a conversation
2. Type your message and press Enter (or click Send)

### Organizing with Projects
1. Click the "+" button next to "Projects" in the sidebar
2. Enter a project name
3. Chats created while a project is selected will belong to that project

### Keyboard Shortcuts
- `Enter` - Send message
- `Shift+Enter` - New line in message input

## Architecture

- **Frontend**: React + TypeScript + Tailwind CSS + Zustand
- **Backend**: Rust + Tauri + SQLite
- **Engine**: the `claude` CLI in headless streaming mode, one process per turn

## Data Storage

All data is stored locally in SQLite:
- **Location**: `~/.local/share/claude-lite/claude.db` (Linux)
- **Location**: `~/Library/Application Support/claude-lite/claude.db` (macOS)
- **Location**: `%APPDATA%\claude-lite\claude.db` (Windows)

## Project Structure

```
claude-lite/
├── src/                    # Frontend (React)
│   ├── components/        # UI components
│   ├── store/            # Zustand stores
│   └── lib/              # Utilities & types
├── src-tauri/             # Backend (Rust)
│   └── src/
│       ├── commands/     # Tauri commands
│       └── db/          # Database logic
└── README.md
```

## License

MIT

## Contributing

Contributions welcome! Please open an issue or PR.
