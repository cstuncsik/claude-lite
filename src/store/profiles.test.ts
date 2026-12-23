import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { Profile } from '../lib/types';

vi.mock('../lib/tauri', () => ({
  listProfiles: vi.fn(),
  activeProfile: vi.fn(),
  openProfile: vi.fn(),
  createProfile: vi.fn(),
  deleteProfile: vi.fn(),
  profileStatus: vi.fn(),
  loginProfile: vi.fn(),
  setProfileApiKey: vi.fn(),
  getMcpConfig: vi.fn(),
  saveMcpConfig: vi.fn(),
  listProjects: vi.fn(),
  listChats: vi.fn(),
  listMessages: vi.fn(),
}));

import * as api from '../lib/tauri';
import { useProfilesStore } from './profiles';
import { useProjectsStore } from './projects';
import { useChatsStore } from './chats';

const initialState = useProfilesStore.getState();
const initialChats = useChatsStore.getState();

const home: Profile = { id: 'home', name: 'Home', auth_kind: 'subscription', created_at: '' };
const work: Profile = { id: 'work', name: 'Work', auth_kind: 'api_key', created_at: '' };

beforeEach(() => {
  vi.clearAllMocks();
  useProfilesStore.setState(initialState, true);
  useChatsStore.setState(initialChats, true);
  vi.mocked(api.listProjects).mockResolvedValue([]);
  vi.mocked(api.listChats).mockResolvedValue([]);
  vi.mocked(api.profileStatus).mockResolvedValue({ loggedIn: true });
});

describe('useProfilesStore', () => {
  it('init loads the profiles, the active one and its status', async () => {
    vi.mocked(api.listProfiles).mockResolvedValue([home, work]);
    vi.mocked(api.activeProfile).mockResolvedValue('work');

    await useProfilesStore.getState().init();

    const s = useProfilesStore.getState();
    expect(s.profiles).toEqual([home, work]);
    expect(s.currentId).toBe('work');
    expect(api.profileStatus).toHaveBeenCalledWith('work');
    expect(s.status).toEqual({ loggedIn: true });
  });

  it('open asks for that profile\'s window and keeps what is on screen', async () => {
    const project = { id: 'p', name: 'P', settings_json: '{}', created_at: '', updated_at: '' };
    const chat = { id: 'c', title: 'C', permission_mode: 'manual' as const, created_at: '', updated_at: '' };
    useProfilesStore.setState({ profiles: [home, work], currentId: 'home' });
    useProjectsStore.setState({ currentProject: project });
    useChatsStore.setState({ currentChat: chat });
    let busyDuringOpen = true;
    vi.mocked(api.openProfile).mockImplementation(async () => {
      busyDuringOpen = useProfilesStore.getState().isBusy;
    });

    await useProfilesStore.getState().open('work');

    expect(api.openProfile).toHaveBeenCalledWith('work');
    expect(busyDuringOpen).toBe(false);
    expect(useProfilesStore.getState().currentId).toBe('home');
    expect(useProjectsStore.getState().currentProject).toEqual(project);
    expect(useChatsStore.getState().currentChat).toEqual(chat);
    expect(api.listProjects).not.toHaveBeenCalled();
    expect(api.listChats).not.toHaveBeenCalled();
  });

  it('create opens the new profile\'s window', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.createProfile).mockResolvedValue(work);

    expect(await useProfilesStore.getState().create('Work', 'api_key')).toBe(true);

    expect(api.openProfile).toHaveBeenCalledWith('work');
    expect(useProfilesStore.getState().currentId).toBe('home');
  });

  // Every window, this one too, reloads the list when the backend says it changed.
  it('create and remove leave the list to the reload', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.createProfile).mockResolvedValue(work);

    await useProfilesStore.getState().create('Work', 'api_key');
    expect(useProfilesStore.getState().profiles).toEqual([home]);

    useProfilesStore.setState({ profiles: [home, work] });
    await useProfilesStore.getState().remove('work');
    expect(useProfilesStore.getState().profiles).toEqual([home, work]);
  });

  it('loadProfiles replaces the list and leaves isBusy and error alone', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home', isBusy: true, error: 'x' });
    vi.mocked(api.listProfiles).mockResolvedValue([home, work]);

    await useProfilesStore.getState().loadProfiles();

    const s = useProfilesStore.getState();
    expect(s.profiles).toEqual([home, work]);
    expect(s.isBusy).toBe(true);
    expect(s.error).toBe('x');
  });

  it('loadProfiles keeps the list and shows the error when it fails', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.listProfiles).mockRejectedValue('Database error');

    await useProfilesStore.getState().loadProfiles();

    const s = useProfilesStore.getState();
    expect(s.profiles).toEqual([home]);
    expect(s.error).toBe('Database error');
  });

  it('open clears an earlier error when the window opens', async () => {
    useProfilesStore.setState({ profiles: [home, work], currentId: 'home', error: 'Window error' });
    vi.mocked(api.openProfile).mockResolvedValue(undefined);

    await useProfilesStore.getState().open('work');

    expect(useProfilesStore.getState().error).toBeNull();
  });

  it('a create stays busy until its window is open', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.createProfile).mockResolvedValue(work);
    let opened = () => {};
    vi.mocked(api.openProfile).mockReturnValue(new Promise<void>((resolve) => (opened = resolve)));

    const created = useProfilesStore.getState().create('Work', 'api_key');
    await vi.waitFor(() => expect(api.openProfile).toHaveBeenCalledWith('work'));
    expect(useProfilesStore.getState().isBusy).toBe(true);

    opened();
    expect(await created).toBe(true);
    expect(useProfilesStore.getState().isBusy).toBe(false);
  });

  it('a create that cannot open the window still resolves true', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.createProfile).mockResolvedValue(work);
    vi.mocked(api.openProfile).mockRejectedValue('Window error');

    expect(await useProfilesStore.getState().create('Work', 'api_key')).toBe(true);

    const s = useProfilesStore.getState();
    expect(s.error).toBe('Window error');
    expect(s.isBusy).toBe(false);
  });

  it('a create the backend refuses resolves false and opens nothing', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.createProfile).mockRejectedValue('Database error');

    expect(await useProfilesStore.getState().create('Home', 'subscription')).toBe(false);

    expect(api.openProfile).not.toHaveBeenCalled();
    expect(useProfilesStore.getState().error).toBe('Database error');
  });

  it('remove asks the backend to delete and opens no window', async () => {
    useProfilesStore.setState({ profiles: [home, work], currentId: 'work' });

    await useProfilesStore.getState().remove('work');

    expect(api.deleteProfile).toHaveBeenCalledWith('work');
    expect(api.openProfile).not.toHaveBeenCalled();
  });

  it('remove shows the backend\'s refusal', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.deleteProfile).mockRejectedValue('Cannot delete the only profile');

    await useProfilesStore.getState().remove('home');

    expect(api.deleteProfile).toHaveBeenCalledWith('home');
    expect(useProfilesStore.getState().error).toBe('Cannot delete the only profile');
    expect(useProfilesStore.getState().profiles).toEqual([home]);
  });

  it('a failed action lands in error and clears the busy flag', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });
    vi.mocked(api.loginProfile).mockRejectedValue('Login timed out');

    await useProfilesStore.getState().login();

    const s = useProfilesStore.getState();
    expect(s.error).toBe('Login timed out');
    expect(s.isBusy).toBe(false);
  });

  describe('MCP config', () => {
    const text = '{"mcpServers":{"echo":{"command":"node"}}}';
    const warnings = { c1: [{ name: 'broken', status: 'failed' }] };

    beforeEach(() => {
      useProfilesStore.setState({ profiles: [home, work], currentId: 'home' });
      useChatsStore.setState({ mcpServers: warnings });
    });

    it('loads the current profile\'s text', async () => {
      vi.mocked(api.getMcpConfig).mockResolvedValue(text);

      expect(await useProfilesStore.getState().loadMcpConfig()).toBe(text);
      expect(api.getMcpConfig).toHaveBeenCalledWith('home');
    });

    it('loads nothing and shows the error when reading fails', async () => {
      vi.mocked(api.getMcpConfig).mockRejectedValue('IO error');

      expect(await useProfilesStore.getState().loadMcpConfig()).toBeNull();
      expect(useProfilesStore.getState().error).toBe('IO error');
    });

    it('saves the text for the current profile', async () => {
      vi.mocked(api.saveMcpConfig).mockResolvedValue(undefined);

      expect(await useProfilesStore.getState().saveMcpConfig(text)).toBe(true);
      expect(api.saveMcpConfig).toHaveBeenCalledWith('home', text);
    });

    it('clears the chats\' server warnings after a save', async () => {
      vi.mocked(api.saveMcpConfig).mockResolvedValue(undefined);

      await useProfilesStore.getState().saveMcpConfig(text);

      expect(useChatsStore.getState().mcpServers).toEqual({});
    });

    // The editor shows the refusal. The store's error belongs to whatever failed before.
    it('hands a refused save to the caller and leaves the error and the server warnings alone', async () => {
      vi.mocked(api.saveMcpConfig).mockRejectedValue('Server "echo": unknown type');
      useProfilesStore.setState({ error: 'Login timed out' });

      await expect(useProfilesStore.getState().saveMcpConfig(text)).rejects.toBe('Server "echo": unknown type');

      const s = useProfilesStore.getState();
      expect(s.error).toBe('Login timed out');
      expect(s.isBusy).toBe(false);
      expect(useChatsStore.getState().mcpServers).toEqual(warnings);
    });
  });
});
