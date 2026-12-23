import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { Profile } from '../lib/types';

vi.mock('../lib/tauri', () => ({
  listProfiles: vi.fn(),
  activeProfile: vi.fn(),
  selectProfile: vi.fn(),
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

  it('select switches the backend, drops the open project and chat, and reloads the lists', async () => {
    useProfilesStore.setState({ profiles: [home, work], currentId: 'home' });
    useProjectsStore.setState({
      currentProject: { id: 'p', name: 'P', settings_json: '{}', created_at: '', updated_at: '' },
    });
    useChatsStore.setState({ currentChat: { id: 'c', title: 'C', permission_mode: 'manual', created_at: '', updated_at: '' } });

    await useProfilesStore.getState().select('work');

    expect(api.selectProfile).toHaveBeenCalledWith('work');
    expect(useProfilesStore.getState().currentId).toBe('work');
    expect(useProjectsStore.getState().currentProject).toBeNull();
    expect(useChatsStore.getState().currentChat).toBeNull();
    expect(api.listProjects).toHaveBeenCalled();
    expect(api.listChats).toHaveBeenCalled();
  });

  it('remove switches away from the current profile before deleting it', async () => {
    useProfilesStore.setState({ profiles: [home, work], currentId: 'work' });

    await useProfilesStore.getState().remove('work');

    expect(api.selectProfile).toHaveBeenCalledWith('home');
    expect(vi.mocked(api.selectProfile).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(api.deleteProfile).mock.invocationCallOrder[0],
    );
    expect(useProfilesStore.getState().profiles).toEqual([home]);
    expect(useProfilesStore.getState().currentId).toBe('home');
  });

  it('remove refuses to delete the only profile', async () => {
    useProfilesStore.setState({ profiles: [home], currentId: 'home' });

    await useProfilesStore.getState().remove('home');

    expect(api.deleteProfile).not.toHaveBeenCalled();
    expect(useProfilesStore.getState().error).toContain('only profile');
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

    it('drops text that arrives after the profile changed', async () => {
      vi.mocked(api.getMcpConfig).mockImplementation(async () => {
        useProfilesStore.setState({ currentId: 'work' });
        return text;
      });

      expect(await useProfilesStore.getState().loadMcpConfig()).toBeNull();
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

    it('does not report a save as done once the profile changed', async () => {
      vi.mocked(api.saveMcpConfig).mockImplementation(async () => {
        useProfilesStore.setState({ currentId: 'work' });
      });

      expect(await useProfilesStore.getState().saveMcpConfig(text)).toBe(false);
    });
  });
});
