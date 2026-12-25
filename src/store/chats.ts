import { create } from 'zustand';
import type { Block, Chat, Effort, McpServerStatus, Message, MessageImage, MessageDocument, PermissionMode, PermissionRequest, StreamChunk } from '../lib/types';
import * as api from '../lib/tauri';

interface ChatsState {
  chats: Chat[];
  currentChat: Chat | null;
  messages: Message[];
  isLoading: boolean;
  isSending: boolean;
  // The running turn so far. It belongs to streamingChatId, which may not be the chat on screen.
  streamingBlocks: Block[];
  streamingChatId: string | null;
  // Chat id to why its last turn failed. Kept until that chat's next turn, so it is still
  // there when the user comes back from another chat.
  turnErrors: Record<string, string>;
  // Tool calls of the running turn that wait for Allow or Deny.
  permissions: PermissionRequest[];
  // Chat id to the MCP servers its last turn started. Kept while the next turn starts them again.
  mcpServers: Record<string, McpServerStatus[]>;
  error: string | null;

  loadChats: (projectId?: string) => Promise<void>;
  selectChat: (chat: Chat) => Promise<void>;
  createChat: (projectId?: string) => Promise<Chat>;
  deleteChat: (chatId: string) => Promise<void>;
  sendMessage: (content: string, projectId?: string, model?: string, images?: MessageImage[], effort?: Effort, documents?: MessageDocument[]) => Promise<void>;
  handleStreamChunk: (chunk: StreamChunk) => void;
  answerPermission: (requestId: string, allow: boolean) => Promise<void>;
  setPermissionMode: (mode: PermissionMode) => Promise<void>;
  clearMessages: () => void;
}

/** Fold a streamed chunk into the turn. Mirrors `apply` in src-tauri/src/engine.rs. */
export function applyChunk(blocks: Block[], chunk: StreamChunk): Block[] {
  switch (chunk.kind) {
    case 'text': {
      const last = blocks[blocks.length - 1];
      return last?.type === 'text'
        ? [...blocks.slice(0, -1), { ...last, text: last.text + chunk.delta }]
        : [...blocks, { type: 'text', text: chunk.delta }];
    }
    case 'thinking': {
      const last = blocks[blocks.length - 1];
      return last?.type === 'thinking'
        ? [...blocks.slice(0, -1), { ...last, text: last.text + chunk.delta }]
        : [...blocks, { type: 'thinking', text: chunk.delta }];
    }
    case 'tool_use':
      return [...blocks, { type: 'tool', id: chunk.id, name: chunk.name, input: chunk.input, result: null, is_error: false }];
    case 'tool_result':
      return blocks.map((b) =>
        b.type === 'tool' && b.id === chunk.id ? { ...b, result: chunk.content, is_error: chunk.is_error } : b,
      );
    default:
      return blocks;
  }
}

export const useChatsStore = create<ChatsState>((set, get) => ({
  chats: [],
  currentChat: null,
  messages: [],
  isLoading: false,
  isSending: false,
  streamingBlocks: [],
  streamingChatId: null,
  turnErrors: {},
  permissions: [],
  mcpServers: {},
  error: null,

  loadChats: async (projectId) => {
    set({ isLoading: true, error: null });
    try {
      const chats = await api.listChats(projectId);
      set({ chats, isLoading: false });
    } catch (error) {
      set({ error: String(error), isLoading: false });
    }
  },

  selectChat: async (chat) => {
    set({ currentChat: chat, isLoading: true, error: null, messages: [] });
    // An answer that arrives after the user opened another chat is not for the screen.
    const here = () => get().currentChat?.id === chat.id;
    try {
      const messages = await api.listMessages(chat.id);
      if (here()) set({ messages, isLoading: false });
    } catch (error) {
      if (here()) set({ error: String(error), isLoading: false });
    }
  },

  createChat: async (projectId) => {
    set({ isLoading: true, error: null });
    try {
      const chat = await api.createChat(projectId);
      set((state) => ({
        chats: [chat, ...state.chats],
        currentChat: chat,
        messages: [],
        isLoading: false,
      }));
      return chat;
    } catch (error) {
      set({ error: String(error), isLoading: false });
      throw error;
    }
  },

  deleteChat: async (chatId) => {
    set({ isLoading: true, error: null });
    try {
      await api.deleteChat(chatId);
      set((state) => ({
        chats: state.chats.filter((c) => c.id !== chatId),
        currentChat: state.currentChat?.id === chatId ? null : state.currentChat,
        messages: state.currentChat?.id === chatId ? [] : state.messages,
        isLoading: false,
      }));
    } catch (error) {
      set({ error: String(error), isLoading: false });
      throw error;
    }
  },

  sendMessage: async (content, projectId, model, images, effort, documents) => {
    const chat = get().currentChat;
    if (!chat) return;

    // Add user message optimistically
    const userMessage: Message = {
      id: `temp-${Date.now()}`,
      chat_id: chat.id,
      role: 'user',
      content,
      images,
      documents,
      model,
      created_at: new Date().toISOString(),
    };

    set((state) => ({
      messages: [...state.messages, userMessage],
      isSending: true,
      streamingBlocks: [],
      streamingChatId: chat.id,
      turnErrors: Object.fromEntries(Object.entries(state.turnErrors).filter(([id]) => id !== chat.id)),
      permissions: [],
      error: null,
    }));

    try {
      const reply = await api.sendMessage(chat.id, content, projectId, model, images, effort, documents);
      // The user may have opened another chat meanwhile. This one reloads when they come back.
      const here = get().currentChat?.id === chat.id;
      set((state) => ({
        messages: here ? [...state.messages, reply] : state.messages,
        streamingBlocks: [],
        streamingChatId: null,
        isSending: false,
      }));

      // Auto-generate title after first exchange (user + assistant message)
      if (here && get().messages.length === 2 && chat.title === 'New Chat') {
        try {
          const title = await api.generateTitle(chat.id, content, reply.content);
          await api.updateChatTitle(chat.id, title);
          set((state) => ({
            currentChat: state.currentChat?.id === chat.id ? { ...state.currentChat, title } : state.currentChat,
            chats: state.chats.map((c) => (c.id === chat.id ? { ...c, title } : c)),
          }));
        } catch (error) {
          console.error('Failed to generate title:', error);
        }
      }
    } catch (error) {
      // What streamed before the failure stays on screen, next to the error. Both belong to
      // the turn's chat: the user may have another one open by now.
      set((state) => ({
        turnErrors: { ...state.turnErrors, [chat.id]: String(error) },
        isSending: false,
        permissions: [],
      }));
    }
  },

  handleStreamChunk: (chunk) => {
    set((state) => {
      if (chunk.chat_id !== state.streamingChatId) return state;
      if (chunk.kind === 'permission') return { permissions: [...state.permissions, chunk] };
      if (chunk.kind === 'mcp_servers') return { mcpServers: { ...state.mcpServers, [chunk.chat_id]: chunk.servers } };
      return {
        streamingBlocks: applyChunk(state.streamingBlocks, chunk),
        // A result means the call was settled, whoever answered.
        permissions:
          chunk.kind === 'tool_result'
            ? state.permissions.filter((p) => p.tool_use_id !== chunk.id)
            : state.permissions,
      };
    });
  },

  answerPermission: async (requestId, allow) => {
    const { streamingChatId } = get();
    if (!streamingChatId) return;
    try {
      await api.answerPermission(streamingChatId, requestId, allow);
      set((state) => ({ permissions: state.permissions.filter((p) => p.request_id !== requestId) }));
    } catch (error) {
      set({ error: String(error) });
    }
  },

  setPermissionMode: async (mode) => {
    const chat = get().currentChat;
    if (!chat) return;
    try {
      await api.setChatPermissionMode(chat.id, mode);
      const withMode = (c: Chat) => (c.id === chat.id ? { ...c, permission_mode: mode } : c);
      set((state) => ({
        currentChat: state.currentChat && withMode(state.currentChat),
        chats: state.chats.map(withMode),
      }));
    } catch (error) {
      set({ error: String(error) });
    }
  },

  clearMessages: () => {
    set({ messages: [] });
  },
}));
