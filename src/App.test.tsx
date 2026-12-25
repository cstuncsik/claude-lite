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

  it('says so when a listener could not be registered, and still stops the other one', async () => {
    const stopProfiles = vi.fn();
    vi.mocked(api.onStreamChunk).mockRejectedValue('event.listen not allowed');
    vi.mocked(api.onProfilesChanged).mockResolvedValue(stopProfiles);

    const app = render(<App />);

    await waitFor(() =>
      expect(useProfilesStore.getState().error).toBe('This window gets no updates: event.listen not allowed'),
    );
    app.unmount();
    await waitFor(() => expect(stopProfiles).toHaveBeenCalledTimes(1));
  });

  it('stops both listeners when it unmounts', async () => {
    const [stopChunks, stopProfiles] = [vi.fn(), vi.fn()];
    vi.mocked(api.onStreamChunk).mockResolvedValue(stopChunks);
    vi.mocked(api.onProfilesChanged).mockResolvedValue(stopProfiles);

    render(<App />).unmount();

    await waitFor(() => expect(stopChunks).toHaveBeenCalledTimes(1));
    expect(stopProfiles).toHaveBeenCalledTimes(1);
  });
});
