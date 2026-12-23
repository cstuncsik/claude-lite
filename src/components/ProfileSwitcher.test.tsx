import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Profile } from '../lib/types';

vi.mock('../lib/tauri', () => ({
  listProfiles: vi.fn(),
  activeProfile: vi.fn(),
  openProfile: vi.fn(),
  createProfile: vi.fn(),
  profileStatus: vi.fn(),
  getMcpConfig: vi.fn(),
  saveMcpConfig: vi.fn(),
  setProfileApiKey: vi.fn(),
}));

import * as api from '../lib/tauri';
import { useProfilesStore } from '../store/profiles';
import ProfileSwitcher from './ProfileSwitcher';

const initialState = useProfilesStore.getState();
const home: Profile = { id: 'home', name: 'Home', auth_kind: 'api_key', created_at: '' };
const work: Profile = { id: 'work', name: 'Work', auth_kind: 'api_key', created_at: '' };
const side: Profile = { id: 'side', name: 'Side', auth_kind: 'subscription', created_at: '' };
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

describe('ProfileSwitcher windows', () => {
  const others = () => screen.findByRole('combobox', { name: 'Other profile' });
  const openWindow = () => userEvent.click(screen.getByRole('button', { name: 'Open window' }));

  beforeEach(() => {
    vi.mocked(api.listProfiles).mockResolvedValue([home, work, side]);
  });

  it('this window\'s profile is shown by name and is not an option of the dropdown', async () => {
    render(<ProfileSwitcher />);

    const options = within(await others()).getAllByRole('option');
    expect(options.map((option) => option.textContent)).toEqual(['Work', 'Side']);
    expect(screen.getByTitle('Home')).toHaveTextContent('Home');
  });

  it('picking another profile opens nothing until Open window is pressed', async () => {
    render(<ProfileSwitcher />);

    await userEvent.selectOptions(await others(), 'side');

    expect(api.openProfile).not.toHaveBeenCalled();
    expect(screen.getByTitle('Home')).toBeInTheDocument();
  });

  it('Open window opens the picked profile', async () => {
    render(<ProfileSwitcher />);

    await userEvent.selectOptions(await others(), 'side');
    await openWindow();

    expect(api.openProfile).toHaveBeenCalledTimes(1);
    expect(api.openProfile).toHaveBeenCalledWith('side');
  });

  it('Open window opens the first other profile when the picked one is gone', async () => {
    render(<ProfileSwitcher />);
    await userEvent.selectOptions(await others(), 'side');

    act(() => useProfilesStore.setState({ profiles: [home, work] }));
    await openWindow();

    expect(api.openProfile).toHaveBeenCalledWith('work');
  });

  it('with one profile there is no dropdown and no Open window button', async () => {
    vi.mocked(api.listProfiles).mockResolvedValue([home]);
    render(<ProfileSwitcher />);

    expect(await screen.findByTitle('Home')).toBeInTheDocument();
    expect(screen.queryByRole('combobox', { name: 'Other profile' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Open window' })).not.toBeInTheDocument();
  });

  it('the delete confirmation names this window\'s profile', async () => {
    render(<ProfileSwitcher />);

    await userEvent.click(await screen.findByRole('button', { name: 'Delete profile' }));

    expect(screen.getByText('Delete "Home" and its chats?')).toBeInTheDocument();
  });

  it('the form closes when the profile was created but its window did not open', async () => {
    vi.mocked(api.createProfile).mockResolvedValue({ ...side, id: 'new', name: 'New' });
    vi.mocked(api.openProfile).mockRejectedValue('Window error');
    render(<ProfileSwitcher />);
    await others();

    await userEvent.click(screen.getByRole('button', { name: 'New profile' }));
    await userEvent.type(screen.getByRole('textbox', { name: 'Profile name' }), 'New');
    await userEvent.click(screen.getByRole('button', { name: 'Create profile' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('Window error');
    expect(screen.queryByRole('textbox', { name: 'Profile name' })).not.toBeInTheDocument();
  });
});

describe('ProfileSwitcher MCP servers', () => {
  it('opens with the profile\'s stored servers', async () => {
    const toggle = await openEditor();

    expect(await screen.findByRole('textbox', { name: 'MCP servers JSON' })).toHaveValue(stored);
    expect(api.getMcpConfig).toHaveBeenCalledWith('home');
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    // A late load must not pull focus out of whatever the user is typing in.
    expect(editor()).not.toHaveFocus();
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
    const toggle = await openEditor();
    await save();
    await screen.findByRole('alert');

    await userEvent.click(screen.getByRole('button', { name: 'Close' }));

    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(editor()).not.toBeInTheDocument();
    expect(toggle).toHaveFocus();
  });

  it('keeps an error that is not about the servers when it is closed', async () => {
    await openEditor();
    act(() => useProfilesStore.setState({ error: 'Login failed' }));

    await userEvent.click(screen.getByRole('button', { name: 'Close' }));

    expect(screen.getByRole('alert')).toHaveTextContent('Login failed');
    expect(editor()).not.toBeInTheDocument();
  });

  it('keeps an error that came after a refused save when it is closed', async () => {
    vi.mocked(api.saveMcpConfig).mockRejectedValue('Server "echo": unknown type');
    vi.mocked(api.setProfileApiKey).mockRejectedValue('Keychain is locked');
    await openEditor();
    await save();
    await screen.findByText('Server "echo": unknown type');
    await userEvent.type(screen.getByLabelText('Replace API key'), 'not-a-key');
    await userEvent.click(screen.getByRole('button', { name: 'Save' }));
    await screen.findByText('Keychain is locked');

    await userEvent.click(screen.getByRole('button', { name: 'Close' }));

    expect(screen.getByRole('alert')).toHaveTextContent('Keychain is locked');
    expect(editor()).not.toBeInTheDocument();
  });

  it('cannot be closed while a save runs', async () => {
    let finish = () => {};
    vi.mocked(api.saveMcpConfig).mockReturnValue(new Promise<void>((resolve) => (finish = resolve)));
    await openEditor();
    await save();

    expect(screen.getByRole('button', { name: 'Close' })).toBeDisabled();
    await act(async () => finish());

    expect(screen.getByRole('button', { name: 'Close' })).toBeEnabled();
    expect(screen.getByText('Saved')).toBeInTheDocument();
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

    // Opened again, the editor belongs to the new profile.
    vi.mocked(api.getMcpConfig).mockResolvedValue(stored);
    const toggle = screen.getByRole('button', { name: 'MCP servers' });
    await waitFor(() => expect(toggle).toBeEnabled());
    await userEvent.click(toggle);
    fireEvent.change(await screen.findByRole('textbox', { name: 'MCP servers JSON' }), { target: { value: edited } });
    await save();

    expect(api.getMcpConfig).toHaveBeenLastCalledWith('work');
    expect(api.saveMcpConfig).toHaveBeenCalledWith('work', edited);
  });
});
