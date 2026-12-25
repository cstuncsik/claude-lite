import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import type { AuthKind, AuthStatus, Chat, Effort, Message, MessageImage, MessageDocument, PermissionMode, Profile, Project, ProjectSettings, StreamChunk } from './types';

// Profiles
export const listProfiles = () => invoke<Profile[]>('list_profiles');
export const activeProfile = () => invoke<string>('active_profile');
export const createProfile = (name: string, authKind: AuthKind, apiKey?: string) =>
  invoke<Profile>('create_profile', { name, authKind, apiKey: apiKey || null });
// Opens the profile's window, or focuses the one it already has.
export const openProfile = (profileId: string) => invoke('open_profile', { profileId });
export const setProfileApiKey = (profileId: string, apiKey: string) =>
  invoke('set_profile_api_key', { profileId, apiKey });
export const deleteProfile = (profileId: string) => invoke('delete_profile', { profileId });
export const profileStatus = (profileId: string) => invoke<AuthStatus>('profile_status', { profileId });
export const loginProfile = (profileId: string) => invoke<AuthStatus>('login_profile', { profileId });
// The profile's MCP servers as `{"mcpServers": {...}}` JSON text.
export const getMcpConfig = (profileId: string) => invoke<string>('get_mcp_config', { profileId });
export const saveMcpConfig = (profileId: string, config: string) =>
  invoke('save_mcp_config', { profileId, config });

// Projects
export const listProjects = () => invoke<Project[]>('list_projects');
export const createProject = (name: string) => invoke<Project>('create_project', { name });
export const getProject = (projectId: string) => invoke<Project>('get_project', { projectId });
export const getProjectSettings = (projectId: string) =>
  invoke<ProjectSettings>('get_project_settings', { projectId });
export const updateProjectSettings = (projectId: string, settings: ProjectSettings) =>
  invoke('update_project_settings', { projectId, settings });
export const deleteProject = (projectId: string) => invoke('delete_project', { projectId });
// Opens the system folder dialog. Resolves to null when the user cancels.
export const pickProjectFolder = (projectId: string) =>
  invoke<Project | null>('pick_project_folder', { projectId });

// Chats
export const listChats = (projectId?: string) =>
  invoke<Chat[]>('list_chats', { projectId: projectId || null });
export const createChat = (projectId?: string) =>
  invoke<Chat>('create_chat', { projectId: projectId || null });
export const getChat = (chatId: string) => invoke<Chat>('get_chat', { chatId });
export const updateChatTitle = (chatId: string, title: string) =>
  invoke('update_chat_title', { chatId, title });
export const deleteChat = (chatId: string) => invoke('delete_chat', { chatId });
export const setChatPermissionMode = (chatId: string, mode: PermissionMode) =>
  invoke('set_chat_permission_mode', { chatId, mode });
export const answerPermission = (chatId: string, requestId: string, allow: boolean) =>
  invoke('answer_permission', { chatId, requestId, allow });

// Messages
export const listMessages = (chatId: string) => invoke<Message[]>('list_messages', { chatId });
export const sendMessage = (chatId: string, content: string, projectId?: string, model?: string, images?: MessageImage[], effort?: Effort, documents?: MessageDocument[]) =>
  invoke<Message>('send_message', {
    chatId,
    content,
    projectId: projectId || null,
    model: model || null,
    images: images || null,
    effort: effort || null,
    documents: documents || null
  });

// Streaming
// Only chunks sent to this window: a listen() without a target also gets every other window's.
// async: outside Tauri getCurrentWebviewWindow() throws, and this makes it a rejection like listen()'s.
export const onStreamChunk = async (callback: (chunk: StreamChunk) => void) => {
  return listen<StreamChunk>('stream_chunk', (event: { payload: StreamChunk }) => {
    callback(event.payload);
  }, { target: getCurrentWebviewWindow().label });
};

// A profile was created or deleted, in any window.
export const onProfilesChanged = (callback: () => void) => listen('profiles_changed', callback);

// AI Title Generation
export const generateTitle = (chatId: string, userMessage: string, assistantResponse: string) =>
  invoke<string>('generate_title', { chatId, userMessage, assistantResponse });
