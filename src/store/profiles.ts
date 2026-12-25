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
  // Reloads the list after any window created or deleted a profile.
  loadProfiles: () => Promise<void>;
  // Opens or focuses that profile's window. This window keeps its own profile.
  open: (profileId: string) => Promise<void>;
  // True when the profile was created, also when its window then failed to open.
  create: (name: string, authKind: AuthKind, apiKey?: string) => Promise<boolean>;
  // Deletes this window's profile. The backend closes the window.
  remove: () => Promise<void>;
  login: () => Promise<void>;
  setApiKey: (apiKey: string) => Promise<void>;
  refreshStatus: () => Promise<void>;
  // The current profile's MCP config text. Null when it could not be read.
  loadMcpConfig: () => Promise<string | null>;
  // True when the text was saved. A refused save throws: the editor shows why, and the store's
  // error stays what it was.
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
        const [profiles, currentId] = await Promise.all([api.listProfiles(), api.windowProfile()]);
        set({ profiles, currentId });
        await get().refreshStatus();
      }),

    loadProfiles: async () => {
      try {
        set({ profiles: await api.listProfiles() });
      } catch (error) {
        set({ error: String(error) });
      }
    },

    open: async (profileId) => {
      set({ error: null });
      try {
        await api.openProfile(profileId);
      } catch (error) {
        set({ error: String(error) });
      }
    },

    create: async (name, authKind, apiKey) => {
      let created = false;
      await run(async () => {
        const { id } = await api.createProfile(name, authKind, apiKey);
        created = true;
        // open keeps its own failure: a window that does not open is not a failed create.
        await get().open(id);
      });
      return created;
    },

    remove: () =>
      run(async () => {
        await api.deleteProfile();
      }),

    login: () =>
      run(async () => {
        set({ status: await api.loginProfile() });
      }),

    setApiKey: (apiKey) =>
      run(async () => {
        await api.setProfileApiKey(apiKey);
        await get().refreshStatus();
      }),

    refreshStatus: async () => {
      set({ status: await api.profileStatus() });
    },

    loadMcpConfig: async () => {
      let text: string | null = null;
      await run(async () => {
        text = await api.getMcpConfig();
      });
      return text;
    },

    saveMcpConfig: async (config) => {
      set({ isBusy: true });
      try {
        await api.saveMcpConfig(config);
        // The warnings under the chats describe the old config.
        useChatsStore.setState({ mcpServers: {} });
      } finally {
        set({ isBusy: false });
      }
      return true;
    },
  };
});
