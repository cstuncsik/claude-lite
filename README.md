# Claude Lite

A lightweight desktop client for Claude AI with local data persistence.

> ⚠️ **Note**: This is not a production-ready application. It's a vibe coding experiment and learning project.

<img width="1598" height="1008" alt="CleanShot 2025-10-17 at 09 49 51" src="https://github.com/user-attachments/assets/e1f046cb-de17-4de3-acf5-a9bd12142fe3" />

## Features

- 💬 Chat with Claude using a Claude subscription login or your own API key
- 🎭 Separate profiles (personas), each with its own account
- 📁 Organize chats into projects
- 🛠️ Tools in a project folder (read, edit, run commands), with a permission prompt before risky ones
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

2. **Run in development mode**
   ```bash
   pnpm tauri dev
   ```

## Profiles

A profile is a persona: its own account, projects and chats. Pick one from the dropdown at the
top of the sidebar, or add one with the "+" next to it. Each profile signs in one of two ways:

- **Claude subscription**: click "Log in" and finish in the browser. The login is stored by the
  `claude` CLI, in that profile's own config directory.
- **API key**: paste a key. It is stored in the OS keychain, never in the database or a file.

The app starts with one profile, "Default" (subscription). Credentials exported in your shell,
such as `ANTHROPIC_API_KEY`, are ignored: a profile only uses its own. Deleting a profile
deletes its chats, its key or login, and its config directory.

Subscription login is for your own use on your own machine.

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

### Tools
A chat can read files, edit them and run commands when its project has a folder.

1. Select the project and click "Choose a folder to use tools" under its name
2. Start a new chat in the project. It works in that folder
3. Tool calls show in the chat, collapsed. Click one to see its input and result
4. When Claude wants to change a file or run a command, the chat asks: **Allow** or **Deny**
5. The buttons under the message box set how much the chat asks: **Ask** (the default),
   **Accept edits** (file edits in the folder run without asking, commands still ask) and
   **Plan** (read and plan only)

A chat keeps the folder it started in. Changing the project's folder only affects new chats,
and chats without a project stay text only.

### Keyboard Shortcuts
- `Enter` - Send message
- `Shift+Enter` - New line in message input

## Architecture

- **Frontend**: React + TypeScript + Tailwind CSS + Zustand
- **Backend**: Rust + Tauri + SQLite
- **Engine**: the `claude` CLI in headless streaming mode, one process per turn

## Data Storage

Chats are stored locally in SQLite, in `claude.db` under the app data directory:
- **Linux**: `~/.local/share/com.csaba.claude-lite/`
- **macOS**: `~/Library/Application Support/com.csaba.claude-lite/`
- **Windows**: `%APPDATA%\com.csaba.claude-lite\`

Each profile's CLI config directory (login, session history) is in `profiles/<id>` next to it.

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
