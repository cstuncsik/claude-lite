import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/react';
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
});
