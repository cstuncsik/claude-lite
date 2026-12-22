import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Chat } from '../lib/types';

vi.mock('../lib/tauri', () => ({ sendMessage: vi.fn() }));

import * as api from '../lib/tauri';
import { useChatsStore } from '../store/chats';
import MessageInput from './MessageInput';

const initialState = useChatsStore.getState();
const chat: Chat = { id: 'c1', title: 'T', permission_mode: 'manual', created_at: '', updated_at: '' };

const send = async (text: string) => {
  const input = screen.getByPlaceholderText('Reply to Claude...');
  await userEvent.type(input, `${text}{Enter}`);
  await waitFor(() => expect(input).toBeEnabled());
};

beforeEach(() => {
  vi.clearAllMocks();
  useChatsStore.setState({ ...initialState, currentChat: chat }, true);
  vi.mocked(api.sendMessage).mockResolvedValue({ id: 'm2', chat_id: 'c1', role: 'assistant', content: 'hey', created_at: '' });
});

describe('MessageInput', () => {
  it('sends with the default model and no effort', async () => {
    render(<MessageInput />);

    await send('hi');

    expect(api.sendMessage).toHaveBeenCalledWith('c1', 'hi', undefined, 'sonnet', [], undefined, []);
  });

  it('sends the chosen effort and keeps it chosen', async () => {
    render(<MessageInput />);
    const trigger = screen.getByRole('button', { name: 'Effort: Default' });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');

    await userEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    await userEvent.click(screen.getByRole('button', { name: 'High' }));
    await send('hi');

    expect(vi.mocked(api.sendMessage).mock.calls[0][5]).toBe('high');
    await userEvent.click(screen.getByRole('button', { name: 'Effort: High' }));
    expect(screen.getByRole('button', { name: 'High' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: 'Low' })).toHaveAttribute('aria-pressed', 'false');
  });

  it('closes the effort menu when the model menu opens', async () => {
    render(<MessageInput />);

    await userEvent.click(screen.getByRole('button', { name: 'Effort: Default' }));
    expect(screen.getByRole('group', { name: 'Effort' })).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Sonnet' }));

    expect(screen.queryByRole('group', { name: 'Effort' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Haiku' })).toBeInTheDocument();
  });
});
