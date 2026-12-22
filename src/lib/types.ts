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
}

export interface Chat {
  id: string;
  project_id?: string;
  title: string;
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
  created_at: string;
}

export interface StreamChunk {
  delta: string;
  done: boolean;
}
