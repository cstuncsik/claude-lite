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
  listProjects: vi.fn(),
  listChats: vi.fn(),
  listMessages: vi.fn(),
}));

import * as api from '../lib/tauri';
import { useProfilesStore } from './profiles';
import { useProjectsStore } from './projects';
import { useChatsStore } from './chats';

const initialState = useProfilesStore.getState();

const home: Profile = { id: 'home', name: 'Home', auth_kind: 'subscription', created_at: '' };
const work: Profile = { id: 'work', name: 'Work', auth_kind: 'api_key', created_at: '' };

beforeEach(() => {
  vi.clearAllMocks();
  useProfilesStore.setState(initialState, true);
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
});
