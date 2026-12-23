import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Chat } from '../lib/types';

vi.mock('../lib/tauri', () => ({ sendMessage: vi.fn(), setChatPermissionMode: vi.fn() }));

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

  it.each([
    ['Low', 'low'],
    ['Medium', 'medium'],
    ['High', 'high'],
    ['XHigh', 'xhigh'],
    ['Max', 'max'],
  ])('sends the effort %s as %s', async (name, effort) => {
    render(<MessageInput />);

    await userEvent.click(screen.getByRole('button', { name: 'Effort: Default' }));
    await userEvent.click(screen.getByRole('button', { name }));
    await send('hi');

    expect(vi.mocked(api.sendMessage).mock.calls[0][5]).toBe(effort);
  });

  it('sends no effort after going back to Default', async () => {
    render(<MessageInput />);

    await userEvent.click(screen.getByRole('button', { name: 'Effort: Default' }));
    await userEvent.click(screen.getByRole('button', { name: 'High' }));
    await userEvent.click(screen.getByRole('button', { name: 'Effort: High' }));
    await userEvent.click(screen.getByRole('button', { name: 'Default' }));
    await send('hi');

    expect(vi.mocked(api.sendMessage).mock.calls[0][5]).toBeUndefined();
  });

  it('keeps the chosen effort marked and returns to the button that opened the menu', async () => {
    render(<MessageInput />);
    const trigger = screen.getByRole('button', { name: 'Effort: Default' });
    expect(trigger).toHaveAttribute('aria-expanded', 'false');

    await userEvent.click(trigger);
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    await userEvent.click(screen.getByRole('button', { name: 'High' }));

    expect(trigger).toHaveAccessibleName('Effort: High');
    expect(trigger).toHaveFocus();
    await userEvent.click(trigger);
    expect(screen.getByRole('button', { name: 'High' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: 'Low' })).toHaveAttribute('aria-pressed', 'false');
  });

  it('marks the chosen model and sends it', async () => {
    render(<MessageInput />);
    const trigger = screen.getByRole('button', { name: 'Sonnet' });

    await userEvent.click(trigger);
    const menu = within(screen.getByRole('group', { name: 'Model' }));
    expect(menu.getByRole('button', { name: 'Sonnet' })).toHaveAttribute('aria-pressed', 'true');
    expect(menu.getByRole('button', { name: 'Opus' })).toHaveAttribute('aria-pressed', 'false');
    await userEvent.click(menu.getByRole('button', { name: 'Opus' }));

    expect(trigger).toHaveAccessibleName('Opus');
    expect(trigger).toHaveFocus();
    await send('hi');
    expect(vi.mocked(api.sendMessage).mock.calls[0][3]).toBe('opus');
  });

  it('leaves focus where it is when the same chat gets a new title', () => {
    render(
      <>
        <MessageInput />
        <input aria-label="Elsewhere" />
      </>,
    );
    const elsewhere = screen.getByRole('textbox', { name: 'Elsewhere' });
    elsewhere.focus();

    act(() => useChatsStore.setState({ currentChat: { ...chat, title: 'Named' } }));

    expect(elsewhere).toHaveFocus();
  });

  it('returns to the message box after a permission mode is picked', async () => {
    useChatsStore.setState({ currentChat: { ...chat, cwd: '/p' } });
    render(<MessageInput />);

    await userEvent.click(screen.getByRole('button', { name: 'Plan' }));

    expect(api.setChatPermissionMode).toHaveBeenCalledWith('c1', 'plan');
    expect(screen.getByPlaceholderText('Reply to Claude...')).toHaveFocus();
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
