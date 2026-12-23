import { describe, it, expect, vi } from 'vitest';
import { render, waitFor } from '@testing-library/react';
import type { Profile } from './lib/types';

vi.mock('./lib/tauri', () => ({
  onStreamChunk: vi.fn(() => Promise.resolve(() => {})),
  onProfilesChanged: vi.fn(() => Promise.resolve(() => {})),
  listProfiles: vi.fn(),
}));
vi.mock('./components/Sidebar', () => ({ default: () => null }));
vi.mock('./components/ChatView', () => ({ default: () => null }));

import * as api from './lib/tauri';
import { useProfilesStore } from './store/profiles';
import App from './App';

describe('App', () => {
  it('reloads the profile list when any window created or deleted a profile', async () => {
    const work: Profile = { id: 'work', name: 'Work', auth_kind: 'api_key', created_at: '' };
    vi.mocked(api.listProfiles).mockResolvedValue([work]);
    render(<App />);

    vi.mocked(api.onProfilesChanged).mock.calls[0][0]();

    await waitFor(() => expect(useProfilesStore.getState().profiles).toEqual([work]));
  });
});
