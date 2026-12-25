import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { Block, Chat, Message, StreamChunk } from '../lib/types';

vi.mock('../lib/tauri', () => ({
  listChats: vi.fn(),
  listMessages: vi.fn(),
  createChat: vi.fn(),
  deleteChat: vi.fn(),
  sendMessage: vi.fn(),
  answerPermission: vi.fn(),
  setChatPermissionMode: vi.fn(),
  generateTitle: vi.fn(),
  updateChatTitle: vi.fn(),
}));

import * as api from '../lib/tauri';
import { applyChunk, useChatsStore } from './chats';

const initialState = useChatsStore.getState();

const makeChat = (over: Partial<Chat> = {}): Chat => ({
  id: 'chat-1',
  title: 'New Chat',
  permission_mode: 'manual',
  created_at: '',
  updated_at: '',
  ...over,
});

beforeEach(() => {
  vi.clearAllMocks();
  useChatsStore.setState(initialState, true);
});

describe('applyChunk', () => {
  const fold = (chunks: StreamChunk[]) => chunks.reduce<Block[]>(applyChunk, []);

  it('joins thinking deltas into one block', () => {
    const blocks = fold([
      { chat_id: 'c1', kind: 'thinking', delta: 'a' },
      { chat_id: 'c1', kind: 'thinking', delta: 'b' },
    ]);

    expect(blocks).toEqual([{ type: 'thinking', text: 'ab' }]);
  });

  it('keeps thinking and text apart, in order', () => {
    const blocks = fold([
      { chat_id: 'c1', kind: 'thinking', delta: 'hm' },
      { chat_id: 'c1', kind: 'text', delta: 'Hi' },
      { chat_id: 'c1', kind: 'thinking', delta: 'more' },
    ]);

    expect(blocks).toEqual([
      { type: 'thinking', text: 'hm' },
      { type: 'text', text: 'Hi' },
      { type: 'thinking', text: 'more' },
    ]);
  });

  it('leaves the turn alone when the server list arrives', () => {
    const blocks: Block[] = [{ type: 'text', text: 'Hi' }];

    expect(applyChunk(blocks, { chat_id: 'c1', kind: 'mcp_servers', servers: [] })).toBe(blocks);
  });
});

describe('useChatsStore', () => {
  it('loadChats populates chats and clears loading', async () => {
    const chats = [makeChat({ id: 'a' }), makeChat({ id: 'b' })];
    vi.mocked(api.listChats).mockResolvedValue(chats);

    await useChatsStore.getState().loadChats();

    const s = useChatsStore.getState();
    expect(s.chats).toEqual(chats);
    expect(s.isLoading).toBe(false);
    expect(s.error).toBeNull();
  });

  it('loadChats records an error on failure', async () => {
    vi.mocked(api.listChats).mockRejectedValue(new Error('boom'));

    await useChatsStore.getState().loadChats();

    const s = useChatsStore.getState();
    expect(s.error).toContain('boom');
    expect(s.isLoading).toBe(false);
  });

  it('createChat prepends the new chat and selects it', async () => {
    useChatsStore.setState({ chats: [makeChat({ id: 'old' })] });
    const fresh = makeChat({ id: 'new' });
    vi.mocked(api.createChat).mockResolvedValue(fresh);

    const returned = await useChatsStore.getState().createChat();

    const s = useChatsStore.getState();
    expect(returned).toEqual(fresh);
    expect(s.chats.map((c) => c.id)).toEqual(['new', 'old']);
    expect(s.currentChat).toEqual(fresh);
  });

  it('deleteChat removes the chat and clears the selection when it was current', async () => {
    const chat = makeChat({ id: 'x' });
    useChatsStore.setState({
      chats: [chat, makeChat({ id: 'y' })],
      currentChat: chat,
      messages: [{ id: 'm', chat_id: 'x', role: 'user', content: 'hi', created_at: '' }],
    });
    vi.mocked(api.deleteChat).mockResolvedValue(undefined);

    await useChatsStore.getState().deleteChat('x');

    const s = useChatsStore.getState();
    expect(s.chats.map((c) => c.id)).toEqual(['y']);
    expect(s.currentChat).toBeNull();
    expect(s.messages).toEqual([]);
  });

  it('handleStreamChunk builds the running turn in order', () => {
    useChatsStore.setState({ streamingChatId: 'c1' });
    const { handleStreamChunk } = useChatsStore.getState();

    handleStreamChunk({ chat_id: 'c1', kind: 'text', delta: 'Hel' });
    handleStreamChunk({ chat_id: 'c1', kind: 'text', delta: 'lo' });
    handleStreamChunk({ chat_id: 'c1', kind: 'tool_use', id: 't1', name: 'Read', input: { file_path: 'a' } });
    handleStreamChunk({ chat_id: 'other', kind: 'text', delta: 'not for this turn' });
    handleStreamChunk({ chat_id: 'c1', kind: 'tool_result', id: 't1', content: 'kumquat', is_error: false });
    handleStreamChunk({ chat_id: 'c1', kind: 'text', delta: 'Done' });

    const s = useChatsStore.getState();
    expect(s.streamingBlocks).toEqual([
      { type: 'text', text: 'Hello' },
      { type: 'tool', id: 't1', name: 'Read', input: { file_path: 'a' }, result: 'kumquat', is_error: false },
      { type: 'text', text: 'Done' },
    ]);
  });

  it('keeps the MCP servers the running chat reported', () => {
    // Another chat is on screen: the entry goes under the chat that reported it.
    useChatsStore.setState({ streamingChatId: 'c1', currentChat: makeChat({ id: 'c2' }) });
    const { handleStreamChunk } = useChatsStore.getState();
    const servers = [{ name: 'echo', status: 'connected' }, { name: 'broken', status: 'failed' }];

    handleStreamChunk({ chat_id: 'c1', kind: 'mcp_servers', servers });
    handleStreamChunk({ chat_id: 'other', kind: 'mcp_servers', servers: [{ name: 'x', status: 'failed' }] });

    expect(useChatsStore.getState().mcpServers).toEqual({ c1: servers });
  });

  it('a permission request waits until it is answered, and the answer goes to the running chat', async () => {
    useChatsStore.setState({ streamingChatId: 'c1' });
    const request = { request_id: 'r1', tool_use_id: 't1', tool_name: 'Write', input: {} };
    vi.mocked(api.answerPermission).mockResolvedValue(undefined);

    useChatsStore.getState().handleStreamChunk({ chat_id: 'c1', kind: 'permission', ...request });
    expect(useChatsStore.getState().permissions).toHaveLength(1);

    await useChatsStore.getState().answerPermission('r1', false);

    expect(api.answerPermission).toHaveBeenCalledWith('c1', 'r1', false);
    expect(useChatsStore.getState().permissions).toEqual([]);
  });

  it('a tool result clears the permission request for that call', () => {
    useChatsStore.setState({
      streamingChatId: 'c1',
      permissions: [{ request_id: 'r1', tool_use_id: 't1', tool_name: 'Write', input: {} }],
    });

    useChatsStore.getState().handleStreamChunk({ chat_id: 'c1', kind: 'tool_result', id: 't1', content: 'x', is_error: true });

    expect(useChatsStore.getState().permissions).toEqual([]);
  });

  it('setPermissionMode saves the mode and updates the chat', async () => {
    const chat = makeChat({ id: 'c1' });
    useChatsStore.setState({ currentChat: chat, chats: [chat] });
    vi.mocked(api.setChatPermissionMode).mockResolvedValue(undefined);

    await useChatsStore.getState().setPermissionMode('plan');

    expect(api.setChatPermissionMode).toHaveBeenCalledWith('c1', 'plan');
    const s = useChatsStore.getState();
    expect(s.currentChat?.permission_mode).toBe('plan');
    expect(s.chats[0].permission_mode).toBe('plan');
  });

  it('sendMessage is a no-op without a current chat', async () => {
    await useChatsStore.getState().sendMessage('hi');

    expect(api.sendMessage).not.toHaveBeenCalled();
    expect(useChatsStore.getState().messages).toEqual([]);
  });

  it('sendMessage adds the user message, then the saved reply, and ends the turn', async () => {
    useChatsStore.setState({ currentChat: makeChat({ id: 'c1', title: 'Named' }) });
    const reply: Message = { id: 'm2', chat_id: 'c1', role: 'assistant', content: 'hey', created_at: '' };
    let whileRunning = useChatsStore.getState();
    vi.mocked(api.sendMessage).mockImplementation(async () => {
      whileRunning = useChatsStore.getState();
      return reply;
    });

    await useChatsStore.getState().sendMessage('hello', undefined, 'model-x');

    expect(whileRunning.isSending).toBe(true);
    expect(whileRunning.streamingChatId).toBe('c1');
    expect(whileRunning.messages).toHaveLength(1);
    expect(whileRunning.messages[0]).toMatchObject({ role: 'user', content: 'hello', chat_id: 'c1' });
    const s = useChatsStore.getState();
    expect(s.messages[1]).toEqual(reply);
    expect(s.isSending).toBe(false);
    expect(s.streamingChatId).toBeNull();
    expect(api.generateTitle).not.toHaveBeenCalled();
    expect(api.sendMessage).toHaveBeenCalledWith(
      'c1',
      'hello',
      undefined,
      'model-x',
      undefined,
      undefined,
      undefined,
    );
  });

  it('sendMessage passes the chosen effort on', async () => {
    useChatsStore.setState({ currentChat: makeChat({ id: 'c1', title: 'Named' }) });
    vi.mocked(api.sendMessage).mockResolvedValue({ id: 'm2', chat_id: 'c1', role: 'assistant', content: 'hey', created_at: '' });

    await useChatsStore.getState().sendMessage('hello', undefined, 'sonnet', [], 'high', []);

    expect(api.sendMessage).toHaveBeenCalledWith('c1', 'hello', undefined, 'sonnet', [], 'high', []);
  });

  it('sendMessage keeps the last MCP server list until the new turn reports its own', async () => {
    const broken = [{ name: 'broken', status: 'failed' }];
    useChatsStore.setState({ currentChat: makeChat({ id: 'c1', title: 'Named' }), mcpServers: { c1: broken } });
    let whileRunning = useChatsStore.getState();
    vi.mocked(api.sendMessage).mockImplementation(async () => {
      whileRunning = useChatsStore.getState();
      useChatsStore.getState().handleStreamChunk({ chat_id: 'c1', kind: 'mcp_servers', servers: [] });
      return { id: 'm2', chat_id: 'c1', role: 'assistant', content: 'hey', created_at: '' };
    });

    await useChatsStore.getState().sendMessage('hello');

    expect(whileRunning.mcpServers).toEqual({ c1: broken });
    expect(useChatsStore.getState().mcpServers).toEqual({ c1: [] });
  });

  it('sendMessage titles a new chat after its first exchange', async () => {
    const chat = makeChat({ id: 'c1' });
    useChatsStore.setState({ currentChat: chat, chats: [chat] });
    vi.mocked(api.sendMessage).mockResolvedValue({ id: 'm2', chat_id: 'c1', role: 'assistant', content: 'hey', created_at: '' });
    vi.mocked(api.generateTitle).mockResolvedValue('Greeting');
    vi.mocked(api.updateChatTitle).mockResolvedValue(undefined);

    await useChatsStore.getState().sendMessage('hello');

    expect(api.generateTitle).toHaveBeenCalledWith('c1', 'hello', 'hey');
    expect(api.updateChatTitle).toHaveBeenCalledWith('c1', 'Greeting');
    expect(useChatsStore.getState().chats[0].title).toBe('Greeting');
  });

  it('sendMessage keeps the reply out of another chat the user opened meanwhile', async () => {
    useChatsStore.setState({ currentChat: makeChat({ id: 'c1' }) });
    vi.mocked(api.sendMessage).mockImplementation(async () => {
      useChatsStore.setState({ currentChat: makeChat({ id: 'c2' }), messages: [] });
      return { id: 'm2', chat_id: 'c1', role: 'assistant', content: 'hey', created_at: '' };
    });

    await useChatsStore.getState().sendMessage('hello');

    const s = useChatsStore.getState();
    expect(s.messages).toEqual([]);
    expect(s.isSending).toBe(false);
  });

  it('sendMessage shows the error and drops pending permission requests when the turn fails', async () => {
    useChatsStore.setState({ currentChat: makeChat({ id: 'c1' }) });
    vi.mocked(api.sendMessage).mockImplementation(async () => {
      useChatsStore.getState().handleStreamChunk({ chat_id: 'c1', kind: 'permission', request_id: 'r', tool_use_id: 't', tool_name: 'Bash', input: {} });
      throw new Error('boom');
    });

    await useChatsStore.getState().sendMessage('hello');

    const s = useChatsStore.getState();
    expect(s.error).toBeNull();
    expect(s.turnErrors.c1).toContain('boom');
    expect(s.isSending).toBe(false);
    expect(s.permissions).toEqual([]);
  });

  it('sendMessage keeps a failed turn\'s error with its chat when another chat is open by then', async () => {
    useChatsStore.setState({ currentChat: makeChat({ id: 'c1' }) });
    vi.mocked(api.listMessages).mockResolvedValue([]);
    vi.mocked(api.sendMessage).mockImplementation(async () => {
      await useChatsStore.getState().selectChat(makeChat({ id: 'c2' }));
      throw new Error('boom');
    });

    await useChatsStore.getState().sendMessage('hello');

    const failed = useChatsStore.getState();
    expect(failed.currentChat?.id).toBe('c2');
    expect(failed.error).toBeNull();
    expect(failed.turnErrors.c1).toContain('boom');

    // A turn in the other chat leaves it alone: it is still there when the user comes back.
    vi.mocked(api.sendMessage).mockResolvedValue({ id: 'm2', chat_id: 'c2', role: 'assistant', content: 'hey', created_at: '' });
    await useChatsStore.getState().sendMessage('elsewhere');

    expect(api.sendMessage).toHaveBeenLastCalledWith('c2', 'elsewhere', undefined, undefined, undefined, undefined, undefined);
    expect(useChatsStore.getState().turnErrors.c1).toContain('boom');
  });

  it('sendMessage drops the error of the chat\'s turn before', async () => {
    useChatsStore.setState({ currentChat: makeChat({ id: 'c1', title: 'Named' }), turnErrors: { c1: 'boom', c2: 'other' } });
    let whileRunning = useChatsStore.getState();
    vi.mocked(api.sendMessage).mockImplementation(async () => {
      whileRunning = useChatsStore.getState();
      return { id: 'm2', chat_id: 'c1', role: 'assistant', content: 'hey', created_at: '' };
    });

    await useChatsStore.getState().sendMessage('again');

    expect(whileRunning.turnErrors).toEqual({ c2: 'other' });
    expect(useChatsStore.getState().turnErrors).toEqual({ c2: 'other' });
  });

  it('selectChat drops an answer that arrives after another chat was opened', async () => {
    const message = (chat_id: string): Message => ({ id: `m-${chat_id}`, chat_id, role: 'user', content: chat_id, created_at: '' });
    let arrive: (messages: Message[]) => void = () => {};
    vi.mocked(api.listMessages)
      .mockReturnValueOnce(new Promise((resolve) => (arrive = resolve)))
      .mockResolvedValueOnce([message('c2')]);

    const first = useChatsStore.getState().selectChat(makeChat({ id: 'c1' }));
    await useChatsStore.getState().selectChat(makeChat({ id: 'c2' }));
    arrive([message('c1')]);
    await first;

    expect(useChatsStore.getState().messages).toEqual([message('c2')]);
  });

  it('selectChat drops an error that arrives after another chat was opened', async () => {
    let fail: (error: Error) => void = () => {};
    vi.mocked(api.listMessages)
      .mockReturnValueOnce(new Promise((_, reject) => (fail = reject)))
      .mockResolvedValueOnce([]);

    const first = useChatsStore.getState().selectChat(makeChat({ id: 'c1' }));
    await useChatsStore.getState().selectChat(makeChat({ id: 'c2' }));
    fail(new Error('boom'));
    await first;

    expect(useChatsStore.getState().error).toBeNull();
  });
});
