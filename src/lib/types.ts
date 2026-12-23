export type AuthKind = 'subscription' | 'api_key';

export interface Profile {
  id: string;
  name: string;
  auth_kind: AuthKind;
  created_at: string;
}

// The claude CLI's `auth status --json`; only the fields the UI reads.
export interface AuthStatus {
  loggedIn: boolean;
  authMethod?: string;
  email?: string;
  subscriptionType?: string;
}

export interface Project {
  id: string;
  name: string;
  settings_json: string;
  created_at: string;
  updated_at: string;
}

export interface ProjectSettings {
  model: string;
  system_prompt?: string;
  // Where the project's new chats run tools. Set with the folder picker.
  folder?: string | null;
}

// The CLI's --permission-mode values a chat may use. 'manual' asks before anything risky.
export type PermissionMode = 'manual' | 'acceptEdits' | 'plan';

// The CLI's --effort levels. No choice leaves the level to the CLI.
export type Effort = 'low' | 'medium' | 'high' | 'xhigh' | 'max';

export interface Chat {
  id: string;
  project_id?: string;
  title: string;
  // The folder the chat's tools work in. Without one the chat is text only.
  cwd?: string | null;
  permission_mode: PermissionMode;
  created_at: string;
  updated_at: string;
}

export interface MessageImage {
  data: string; // base64 encoded
  media_type: string;
}

export interface MessageDocument {
  data: string; // base64 encoded
  media_type: string;
  name: string;
}

export interface Message {
  id: string;
  chat_id: string;
  role: 'user' | 'assistant';
  content: string;
  images?: MessageImage[];
  documents?: MessageDocument[];
  model?: string;
  // JSON list of Block, set when the turn has a tool call or thinking.
  blocks?: string | null;
  created_at: string;
}

// One piece of an assistant turn, in order.
export type Block =
  | { type: 'text'; text: string }
  | { type: 'thinking'; text: string }
  | { type: 'tool'; id: string; name: string; input: unknown; result: string | null; is_error: boolean };

// The CLI will not run this tool call until it is answered.
export interface PermissionRequest {
  request_id: string;
  tool_use_id: string;
  tool_name: string;
  input: unknown;
}

// One MCP server of the profile, as the CLI reported it when the turn started.
export interface McpServerStatus {
  name: string;
  status: string;
}

export type StreamChunk = { chat_id: string } & (
  | { kind: 'text'; delta: string }
  | { kind: 'thinking'; delta: string }
  | { kind: 'tool_use'; id: string; name: string; input: unknown }
  | { kind: 'tool_result'; id: string; content: string; is_error: boolean }
  | ({ kind: 'permission' } & PermissionRequest)
  | { kind: 'mcp_servers'; servers: McpServerStatus[] }
);
