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
  max_tokens: number;
  temperature: number;
  // Where the project's new chats run tools. Set with the folder picker.
  folder?: string | null;
}

// The CLI's --permission-mode values a chat may use. 'manual' asks before anything risky.
export type PermissionMode = 'manual' | 'acceptEdits' | 'plan';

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
  // boolean for optimistic local messages; number (0/1) when loaded from SQLite
  extended_thinking?: boolean | number;
  // JSON list of Block, set when the turn used tools.
  blocks?: string | null;
  created_at: string;
}

// One piece of an assistant turn, in order.
export type Block =
  | { type: 'text'; text: string }
  | { type: 'tool'; id: string; name: string; input: unknown; result: string | null; is_error: boolean };

// The CLI will not run this tool call until it is answered.
export interface PermissionRequest {
  request_id: string;
  tool_use_id: string;
  tool_name: string;
  input: unknown;
}

export type StreamChunk = { chat_id: string } & (
  | { kind: 'text'; delta: string }
  | { kind: 'tool_use'; id: string; name: string; input: unknown }
  | { kind: 'tool_result'; id: string; content: string; is_error: boolean }
  | ({ kind: 'permission' } & PermissionRequest)
);
