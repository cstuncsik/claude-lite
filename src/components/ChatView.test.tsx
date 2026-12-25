import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Block, Chat } from '../lib/types';

vi.mock('../lib/tauri', () => ({ answerPermission: vi.fn() }));

import * as api from '../lib/tauri';
import { useChatsStore } from '../store/chats';
import ChatView from './ChatView';

const initialState = useChatsStore.getState();
const chat: Chat = { id: 'c1', title: 'T', cwd: '/work/app', permission_mode: 'manual', created_at: '', updated_at: '' };
const read: Block = { type: 'tool', id: 't1', name: 'Read', input: { file_path: '/work/app/notes.txt' }, result: 'kumquat', is_error: false };

beforeEach(() => {
  vi.clearAllMocks();
  useChatsStore.setState(initialState, true);
  Element.prototype.scrollIntoView = vi.fn(); // not in jsdom
});

describe('ChatView', () => {
  it('shows a stored tool call collapsed, between the text around it', () => {
    const blocks: Block[] = [{ type: 'text', text: 'Looking.' }, read, { type: 'text', text: 'The word is kumquat.' }];
    useChatsStore.setState({
      currentChat: chat,
      messages: [{ id: 'm', chat_id: 'c1', role: 'assistant', content: 'ignored when blocks exist', blocks: JSON.stringify(blocks), created_at: '' }],
    });

    render(<ChatView />);

    const call = screen.getByText('Read').closest('details')!;
    expect(call.open).toBe(false);
    expect(call).toHaveTextContent('/work/app/notes.txt');
    expect(call).toHaveTextContent('done');
    expect(screen.getByText('Looking.')).toBeInTheDocument();
    expect(screen.getByText('The word is kumquat.')).toBeInTheDocument();
    expect(screen.queryByText('ignored when blocks exist')).not.toBeInTheDocument();
  });

  it('makes only a web link a link, so that no click reloads the app in the window', () => {
    const content = `See [the docs](https://example.com/docs "Docs"), [the readme](README.md), [nothing](), [mail](mailto:a@example.com) and [this app](${location.origin}/).`;
    useChatsStore.setState({
      currentChat: chat,
      messages: [{ id: 'm', chat_id: 'c1', role: 'assistant', content, created_at: '' }],
    });

    render(<ChatView />);

    const links = screen.getAllByRole('link');
    expect(links.map((link) => link.getAttribute('href'))).toEqual(['https://example.com/docs']);
    expect(links[0]).toHaveAttribute('title', 'Docs');
    // What is no link still says where it pointed.
    const rest = `, the readme (README.md), nothing, mail (mailto:a@example.com) and this app (${location.origin}/).`;
    expect(screen.getByText((text) => text.endsWith(rest))).toBeInTheDocument();
  });

  it('shows stored thinking collapsed, above the answer', () => {
    const blocks: Block[] = [{ type: 'thinking', text: 'Ben has the dog.' }, { type: 'text', text: 'Ann owns the fish.' }];
    useChatsStore.setState({
      currentChat: chat,
      messages: [{ id: 'm', chat_id: 'c1', role: 'assistant', content: 'Ann owns the fish.', blocks: JSON.stringify(blocks), created_at: '' }],
    });

    render(<ChatView />);

    const thinking = screen.getByText('Thinking').closest('details')!;
    expect(thinking.open).toBe(false);
    expect(thinking).toHaveTextContent('Ben has the dog.');
    expect(screen.getByText('Ann owns the fish.')).toBeVisible();
  });

  it('says thinking while the running turn thinks', () => {
    useChatsStore.setState({ currentChat: chat, isSending: true, streamingChatId: 'c1', streamingBlocks: [{ type: 'thinking', text: 'hm' }] });

    render(<ChatView />);

    expect(screen.getByText('thinking...')).toBeInTheDocument();
  });

  it('says typing once the answer starts', () => {
    useChatsStore.setState({
      currentChat: chat,
      isSending: true,
      streamingChatId: 'c1',
      streamingBlocks: [{ type: 'thinking', text: 'hm' }, { type: 'text', text: 'Hi' }],
    });

    render(<ChatView />);

    expect(screen.getByText('typing...')).toBeInTheDocument();
    expect(screen.queryByText('thinking...')).not.toBeInTheDocument();
  });

  it('says neither after a failed turn, next to what streamed', () => {
    useChatsStore.setState({ currentChat: chat, isSending: false, streamingChatId: 'c1', streamingBlocks: [{ type: 'thinking', text: 'hm' }] });

    render(<ChatView />);

    expect(screen.getByText('hm')).toBeInTheDocument();
    expect(screen.queryByText('typing...')).not.toBeInTheDocument();
    expect(screen.queryByText('thinking...')).not.toBeInTheDocument();
  });

  it('names the MCP servers that are not connected', () => {
    const servers = [{ name: 'echo', status: 'connected' }, { name: 'broken', status: 'failed' }];
    useChatsStore.setState({ currentChat: chat, mcpServers: { c1: servers } });

    render(<ChatView />);

    const status = screen.getByRole('status');
    expect(status).toHaveTextContent('MCP servers: broken (failed)');
    expect(status).not.toHaveTextContent('echo');
  });

  it('keeps one chat\'s MCP warning out of another chat', () => {
    useChatsStore.setState({
      currentChat: { ...chat, id: 'c2' },
      mcpServers: { c1: [{ name: 'broken', status: 'failed' }] },
    });

    render(<ChatView />);

    expect(screen.getByRole('status')).toBeEmptyDOMElement();
  });

  it('shows a permission request with its whole input and sends the answer', async () => {
    vi.mocked(api.answerPermission).mockResolvedValue(undefined);
    const input = { file_path: '/work/app/bye.txt', content: 'bye' };
    useChatsStore.setState({
      currentChat: chat,
      isSending: true,
      streamingChatId: 'c1',
      streamingBlocks: [{ type: 'tool', id: 't2', name: 'Write', input, result: null, is_error: false }],
      permissions: [{ request_id: 'r1', tool_use_id: 't2', tool_name: 'Write', input }],
    });

    render(<ChatView />);

    const prompt = screen.getByRole('group', { name: 'Permission for Write' });
    expect(prompt).toHaveTextContent('"content": "bye"');
    await userEvent.click(screen.getByRole('button', { name: 'Deny' }));

    expect(api.answerPermission).toHaveBeenCalledWith('c1', 'r1', false);
    expect(screen.queryByRole('group', { name: 'Permission for Write' })).not.toBeInTheDocument();
  });

  it('keeps a running turn out of other chats', () => {
    useChatsStore.setState({
      currentChat: { ...chat, id: 'c2' },
      isSending: true,
      streamingChatId: 'c1',
      streamingBlocks: [read],
      permissions: [{ request_id: 'r1', tool_use_id: 't1', tool_name: 'Read', input: {} }],
    });

    render(<ChatView />);

    expect(screen.queryByText('Read')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Allow' })).not.toBeInTheDocument();
  });

  it('shows a failed turn\'s error in its own chat only', () => {
    useChatsStore.setState({ currentChat: { ...chat, id: 'c2' }, turnErrors: { c1: 'boom' } });
    render(<ChatView />);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    // Back in the turn's chat, also when nothing had streamed.
    act(() => useChatsStore.setState({ currentChat: chat }));
    expect(screen.getByRole('alert')).toHaveTextContent('boom');
  });

  it('shows a failed turn\'s error next to another error, not in its place', () => {
    useChatsStore.setState({ currentChat: chat, error: 'no answer sent', turnErrors: { c1: 'boom' } });
    render(<ChatView />);

    expect(screen.getAllByRole('alert').map((alert) => alert.textContent)).toEqual(['no answer sent', 'boom']);
  });
});
