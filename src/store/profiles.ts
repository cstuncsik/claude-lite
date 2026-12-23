import { create } from 'zustand';
import type { AuthKind, AuthStatus, Profile } from '../lib/types';
import * as api from '../lib/tauri';
import { useProjectsStore } from './projects';
import { useChatsStore } from './chats';

interface ProfilesState {
  profiles: Profile[];
  currentId: string | null;
  status: AuthStatus | null;
  isBusy: boolean;
  error: string | null;

  init: () => Promise<void>;
  select: (profileId: string) => Promise<void>;
  create: (name: string, authKind: AuthKind, apiKey?: string) => Promise<void>;
  remove: (profileId: string) => Promise<void>;
  login: () => Promise<void>;
  setApiKey: (apiKey: string) => Promise<void>;
  refreshStatus: () => Promise<void>;
  // The current profile's MCP config text. Null when it could not be read or the profile changed.
  loadMcpConfig: () => Promise<string | null>;
  // True when the text was saved and its profile is still the one on screen. A refused save
  // throws: the editor shows why, and the store's error stays what it was.
  saveMcpConfig: (config: string) => Promise<boolean>;
}

export const useProfilesStore = create<ProfilesState>((set, get) => {
  // Runs an action with the busy flag set, and turns a failure into the store's error.
  const run = async (action: () => Promise<void>) => {
    set({ isBusy: true, error: null });
    try {
      await action();
    } catch (error) {
      set({ error: String(error) });
    } finally {
      set({ isBusy: false });
    }
  };

  return {
    profiles: [],
    currentId: null,
    status: null,
    isBusy: false,
    error: null,

    init: () =>
      run(async () => {
        const [profiles, currentId] = await Promise.all([api.listProfiles(), api.activeProfile()]);
        set({ profiles, currentId });
        await get().refreshStatus();
      }),

    select: (profileId) =>
      run(async () => {
        await api.selectProfile(profileId);
        set({ currentId: profileId, status: null });
        // Projects and chats belong to a profile, so everything on screen is stale now.
        useProjectsStore.getState().selectProject(null);
        await useChatsStore.getState().selectChat(null);
        await Promise.all([
          useProjectsStore.getState().loadProjects(),
          useChatsStore.getState().loadChats(),
          get().refreshStatus(),
        ]);
      }),

    create: (name, authKind, apiKey) =>
      run(async () => {
        const profile = await api.createProfile(name, authKind, apiKey);
        set((state) => ({ profiles: [...state.profiles, profile] }));
        await get().select(profile.id);
      }),

    remove: (profileId) =>
      run(async () => {
        const other = get().profiles.find((p) => p.id !== profileId);
        if (!other) throw new Error('Cannot delete the only profile');
        // The backend refuses to delete the profile that is on screen.
        if (get().currentId === profileId) await get().select(other.id);
        await api.deleteProfile(profileId);
        set((state) => ({ profiles: state.profiles.filter((p) => p.id !== profileId) }));
      }),

    login: () =>
      run(async () => {
        const { currentId } = get();
        if (currentId) set({ status: await api.loginProfile(currentId) });
      }),

    setApiKey: (apiKey) =>
      run(async () => {
        const { currentId } = get();
        if (!currentId) return;
        await api.setProfileApiKey(currentId, apiKey);
        await get().refreshStatus();
      }),

    refreshStatus: async () => {
      const { currentId } = get();
      if (!currentId) return;
      const status = await api.profileStatus(currentId);
      // Ignore the answer if the user switched profile while it was on its way.
      if (get().currentId === currentId) set({ status });
    },

    loadMcpConfig: async () => {
      const { currentId } = get();
      if (!currentId) return null;
      let text: string | null = null;
      await run(async () => {
        text = await api.getMcpConfig(currentId);
      });
      return get().currentId === currentId ? text : null;
    },

    saveMcpConfig: async (config) => {
      const { currentId } = get();
      if (!currentId) return false;
      set({ isBusy: true });
      try {
        await api.saveMcpConfig(currentId, config);
        // The warnings under the chats describe the old config.
        useChatsStore.setState({ mcpServers: {} });
      } finally {
        set({ isBusy: false });
      }
      return get().currentId === currentId;
    },
  };
});
