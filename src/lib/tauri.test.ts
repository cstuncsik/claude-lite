import { describe, it, expect, vi, beforeEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { StreamChunk } from './types';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));
vi.mock('@tauri-apps/api/webviewWindow', () => ({
  getCurrentWebviewWindow: () => ({ label: 'profile-home' }),
}));

import { listChats, createChat, sendMessage, onStreamChunk, getMcpConfig, saveMcpConfig, openProfile, generateTitle, onProfilesChanged } from './tauri';

const invokeMock = vi.mocked(invoke);
const listenMock = vi.mocked(listen);

beforeEach(() => {
  vi.clearAllMocks();
});

describe('tauri IPC wrappers', () => {
  it('listChats() passes projectId: null when omitted', () => {
    listChats();
    expect(invokeMock).toHaveBeenCalledWith('list_chats', { projectId: null });
  });

  it('listChats(id) forwards the project id', () => {
    listChats('proj-1');
    expect(invokeMock).toHaveBeenCalledWith('list_chats', { projectId: 'proj-1' });
  });

  it('createChat() passes projectId: null when omitted', () => {
    createChat();
    expect(invokeMock).toHaveBeenCalledWith('create_chat', { projectId: null });
  });

  it('sendMessage() applies null defaults for optional args', () => {
    sendMessage('chat-1', 'hi');
    expect(invokeMock).toHaveBeenCalledWith('send_message', {
      chatId: 'chat-1',
      content: 'hi',
      projectId: null,
      model: null,
      images: null,
      effort: null,
      documents: null,
    });
  });

  it('sendMessage() forwards every provided argument', () => {
    const images = [{ data: 'aaa', media_type: 'image/png' }];
    const documents = [{ data: 'bbb', media_type: 'application/pdf', name: 'f.pdf' }];
    sendMessage('chat-1', 'hi', 'proj-1', 'claude-x', images, 'high', documents);
    expect(invokeMock).toHaveBeenCalledWith('send_message', {
      chatId: 'chat-1',
      content: 'hi',
      projectId: 'proj-1',
      model: 'claude-x',
      images,
      effort: 'high',
      documents,
    });
  });

  it('getMcpConfig() asks for the profile\'s MCP config', () => {
    getMcpConfig('p');
    expect(invokeMock).toHaveBeenCalledWith('get_mcp_config', { profileId: 'p' });
  });

  it('saveMcpConfig() sends the text for the profile', () => {
    saveMcpConfig('p', '{"mcpServers":{}}');
    expect(invokeMock).toHaveBeenCalledWith('save_mcp_config', { profileId: 'p', config: '{"mcpServers":{}}' });
  });

  it('openProfile() asks for that profile\'s window', () => {
    openProfile('p');
    expect(invokeMock).toHaveBeenCalledWith('open_profile', { profileId: 'p' });
  });

  it('generateTitle() names the chat the title is for', () => {
    generateTitle('chat-1', 'hello', 'hey');
    expect(invokeMock).toHaveBeenCalledWith('generate_title', {
      chatId: 'chat-1',
      userMessage: 'hello',
      assistantResponse: 'hey',
    });
  });

  it('onProfilesChanged listens in every window', () => {
    const cb = vi.fn();
    onProfilesChanged(cb);

    // No target: the event is for all windows.
    expect(listenMock).toHaveBeenCalledWith('profiles_changed', cb);
  });

  it('onStreamChunk listens only for chunks sent to this window', async () => {
    await onStreamChunk(vi.fn());

    expect(listenMock).toHaveBeenCalledWith('stream_chunk', expect.any(Function), { target: 'profile-home' });
  });

  it('onStreamChunk delivers the event payload to the callback', async () => {
    const cb = vi.fn();
    await onStreamChunk(cb);

    const handler = listenMock.mock.calls[0][1] as (e: { payload: StreamChunk }) => void;
    const chunk: StreamChunk = { chat_id: 'chat-1', kind: 'text', delta: 'hello' };
    handler({ payload: chunk });

    expect(cb).toHaveBeenCalledWith(chunk);
  });
});
