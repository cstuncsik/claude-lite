import { create } from 'zustand';
import type { AuthKind, AuthStatus, Profile } from '../lib/types';
import * as api from '../lib/tauri';
import { useChatsStore } from './chats';

interface ProfilesState {
  profiles: Profile[];
  currentId: string | null;
  status: AuthStatus | null;
  isBusy: boolean;
  error: string | null;

  init: () => Promise<void>;
  // Opens or focuses that profile's window. This window keeps its own profile.
  open: (profileId: string) => Promise<void>;
  // True when the profile was created, also when its window then failed to open.
  create: (name: string, authKind: AuthKind, apiKey?: string) => Promise<boolean>;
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

    open: async (profileId) => {
      try {
        await api.openProfile(profileId);
      } catch (error) {
        set({ error: String(error) });
      }
    },

    create: async (name, authKind, apiKey) => {
      let id = '';
      await run(async () => {
        const profile = await api.createProfile(name, authKind, apiKey);
        set((state) => ({ profiles: [...state.profiles, profile] }));
        id = profile.id;
      });
      if (!id) return false;
      // After run, so a window that does not open is not a failed create.
      await get().open(id);
      return true;
    },

    remove: (profileId) =>
      run(async () => {
        const other = get().profiles.find((p) => p.id !== profileId);
        if (!other) throw new Error('Cannot delete the only profile');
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
