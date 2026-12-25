import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Project } from '../lib/types';

vi.mock('../lib/tauri', () => ({
  listProjects: vi.fn(),
  listChats: vi.fn(),
  listProfiles: vi.fn(),
  windowProfile: vi.fn(),
  profileStatus: vi.fn(),
  pickProjectFolder: vi.fn(),
}));

import * as api from '../lib/tauri';
import { useProjectsStore } from '../store/projects';
import Sidebar from './Sidebar';

const initialState = useProjectsStore.getState();
const project: Project = { id: 'a', name: 'Proj', settings_json: '{}', created_at: '', updated_at: '' };
const refusal = "Tools cannot work in /Users/me: it contains, or is inside, claude-lite's own data";

beforeEach(() => {
  vi.clearAllMocks();
  useProjectsStore.setState(initialState, true);
  vi.mocked(api.listProjects).mockResolvedValue([project]);
  vi.mocked(api.listChats).mockResolvedValue([]);
  vi.mocked(api.listProfiles).mockResolvedValue([]);
  vi.mocked(api.windowProfile).mockResolvedValue('home');
  vi.mocked(api.profileStatus).mockResolvedValue({ loggedIn: true });
});

describe('Sidebar project folder', () => {
  it('says why a folder was refused, until a folder is taken', async () => {
    vi.mocked(api.pickProjectFolder).mockRejectedValueOnce(refusal);
    render(<Sidebar />);
    await userEvent.click(await screen.findByRole('button', { name: 'Proj' }));
    const pick = screen.getByRole('button', { name: 'Choose a folder to use tools' });

    await userEvent.click(pick);

    expect(await screen.findByRole('alert')).toHaveTextContent(refusal);

    vi.mocked(api.pickProjectFolder).mockResolvedValue({ ...project, settings_json: '{"folder":"/work/app"}' });
    await userEvent.click(pick);

    expect(await screen.findByRole('button', { name: 'app' })).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
});
