import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Profile } from '../lib/types';

vi.mock('../lib/tauri', () => ({
  listProfiles: vi.fn(),
  activeProfile: vi.fn(),
  profileStatus: vi.fn(),
  getMcpConfig: vi.fn(),
  saveMcpConfig: vi.fn(),
}));

import * as api from '../lib/tauri';
import { useProfilesStore } from '../store/profiles';
import ProfileSwitcher from './ProfileSwitcher';

const initialState = useProfilesStore.getState();
const home: Profile = { id: 'home', name: 'Home', auth_kind: 'api_key', created_at: '' };
const work: Profile = { id: 'work', name: 'Work', auth_kind: 'api_key', created_at: '' };
const stored = '{\n  "mcpServers": {}\n}';
const edited = '{"mcpServers":{"echo":{"command":"node"}}}';

const editor = () => screen.queryByRole('textbox', { name: 'MCP servers JSON' });

// Renders the switcher on the Home profile and clicks "MCP servers".
const openEditor = async () => {
  render(<ProfileSwitcher />);
  const toggle = await screen.findByRole('button', { name: 'MCP servers' });
  await waitFor(() => expect(toggle).toBeEnabled());
  await userEvent.click(toggle);
  return toggle;
};

const save = () => userEvent.click(screen.getByRole('button', { name: 'Save MCP servers' }));

beforeEach(() => {
  vi.clearAllMocks();
  useProfilesStore.setState(initialState, true);
  vi.mocked(api.listProfiles).mockResolvedValue([home, work]);
  vi.mocked(api.activeProfile).mockResolvedValue('home');
  vi.mocked(api.profileStatus).mockResolvedValue({ loggedIn: true });
  vi.mocked(api.getMcpConfig).mockResolvedValue(stored);
  vi.mocked(api.saveMcpConfig).mockResolvedValue(undefined);
});

describe('ProfileSwitcher MCP servers', () => {
  it('opens with the profile\'s stored servers', async () => {
    const toggle = await openEditor();

    expect(await screen.findByRole('textbox', { name: 'MCP servers JSON' })).toHaveValue(stored);
    expect(api.getMcpConfig).toHaveBeenCalledWith('home');
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
  });

  it('saves the edited text and says so until it changes again', async () => {
    await openEditor();
    fireEvent.change(editor()!, { target: { value: edited } });
    await save();

    expect(api.saveMcpConfig).toHaveBeenCalledWith('home', edited);
    expect(await screen.findByText('Saved')).toBeInTheDocument();

    fireEvent.change(editor()!, { target: { value: stored } });
    expect(screen.queryByText('Saved')).not.toBeInTheDocument();
  });

  it('shows why a save was refused and keeps the text', async () => {
    vi.mocked(api.saveMcpConfig).mockRejectedValue('Server "echo": unknown type');
    await openEditor();
    fireEvent.change(editor()!, { target: { value: edited } });
    await save();

    expect(await screen.findByRole('alert')).toHaveTextContent('Server "echo": unknown type');
    expect(editor()).toHaveValue(edited);
    expect(screen.queryByText('Saved')).not.toBeInTheDocument();
  });

  it('stays open when the text is emptied', async () => {
    await openEditor();
    fireEvent.change(editor()!, { target: { value: '' } });

    expect(editor()).toHaveValue('');
  });

  it('drops the refusal message when it is closed', async () => {
    vi.mocked(api.saveMcpConfig).mockRejectedValue('Server "echo": unknown type');
    await openEditor();
    await save();
    await screen.findByRole('alert');

    await userEvent.click(screen.getByRole('button', { name: 'Close' }));

    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(editor()).not.toBeInTheDocument();
  });

  it('does not say saved when reopened after a save that finished while closed', async () => {
    let finish = () => {};
    vi.mocked(api.saveMcpConfig).mockReturnValue(new Promise<void>((resolve) => (finish = resolve)));
    const toggle = await openEditor();
    await save();
    await userEvent.click(screen.getByRole('button', { name: 'Close' }));
    await act(async () => finish());

    await waitFor(() => expect(toggle).toBeEnabled());
    await userEvent.click(toggle);

    expect(await screen.findByRole('textbox', { name: 'MCP servers JSON' })).toBeInTheDocument();
    expect(screen.queryByText('Saved')).not.toBeInTheDocument();
  });

  it('closes when the profile changes', async () => {
    await openEditor();
    expect(editor()).toBeInTheDocument();

    act(() => useProfilesStore.setState({ currentId: 'work' }));

    expect(editor()).not.toBeInTheDocument();
  });

  it('does not show servers that arrive after the profile changed', async () => {
    let arrive = (_text: string) => {};
    vi.mocked(api.getMcpConfig).mockReturnValue(new Promise((resolve) => (arrive = resolve)));
    await openEditor();

    await act(async () => {
      useProfilesStore.setState({ currentId: 'work' });
      arrive(stored);
    });

    expect(editor()).not.toBeInTheDocument();
    expect(api.saveMcpConfig).not.toHaveBeenCalled();
  });
});
