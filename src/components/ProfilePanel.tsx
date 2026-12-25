import { useEffect, useId, useRef, useState } from 'react';
import { useProfilesStore } from '../store/profiles';
import type { AuthKind } from '../lib/types';

const field =
  'w-full px-2 py-1.5 bg-slate-800 text-white text-sm rounded-lg border border-teal-600 focus:outline-none focus:ring-2 focus:ring-teal-400';
const smallButton =
  'px-2 py-1 text-xs rounded-lg border border-teal-600 text-teal-200 hover:bg-slate-700/50 hover:text-white disabled:opacity-50 cursor-pointer disabled:cursor-default transition-colors';

export default function ProfilePanel() {
  const {
    profiles, currentId, status, isBusy, error,
    init, open, create, remove, login, setApiKey, loadMcpConfig, saveMcpConfig,
  } = useProfilesStore();
  const [showNew, setShowNew] = useState(false);
  const [name, setName] = useState('');
  const [authKind, setAuthKind] = useState<AuthKind>('subscription');
  // The new profile's key and this profile's replacement key: two fields, never one value.
  const [newKey, setNewKey] = useState('');
  const [apiKey, setApiKeyInput] = useState('');
  const [confirmDelete, setConfirmDelete] = useState(false);
  // While the delete runs. Not the store's busy flag: a login that runs leaves Cancel alone.
  const [deleting, setDeleting] = useState(false);
  const deleteToggleRef = useRef<HTMLButtonElement>(null);
  const deleteQuestionId = useId();
  const [picked, setPicked] = useState('');
  // The MCP editor's text. Null while the editor is closed.
  const [mcpText, setMcpText] = useState<string | null>(null);
  const [mcpSaved, setMcpSaved] = useState(false);
  // Why the last MCP save was refused. Kept here, not in the store's error: it goes with the editor.
  const [mcpError, setMcpError] = useState<string | null>(null);
  const mcpToggleRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    init();
  }, []);

  const current = profiles.find((p) => p.id === currentId);
  const others = profiles.filter((p) => p.id !== currentId);
  // Falls back to the first one, so a pick deleted from another window cannot go stale.
  const other = others.find((p) => p.id === picked) ?? others[0];

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    if (await create(name, authKind, authKind === 'api_key' ? newKey : undefined)) {
      setName('');
      setNewKey('');
      setShowNew(false);
    }
  };

  const toggleNew = () => {
    // A key typed into a form that is closed is not kept.
    setNewKey('');
    setShowNew(!showNew);
  };

  const cancelDelete = () => {
    // A delete that runs is not taken back by closing its question.
    if (deleting) return;
    setConfirmDelete(false);
    deleteToggleRef.current?.focus();
  };

  const handleDelete = async () => {
    setDeleting(true);
    await remove();
    setDeleting(false);
  };

  const handleSaveKey = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!apiKey.trim()) return;
    await setApiKey(apiKey);
    setApiKeyInput('');
  };

  const saveMcp = async (text: string) => {
    setMcpError(null);
    try {
      setMcpSaved(await saveMcpConfig(text));
    } catch (error) {
      setMcpSaved(false);
      setMcpError(String(error));
    }
  };

  const closeMcp = () => {
    setMcpText(null);
    setMcpSaved(false);
    setMcpError(null);
    mcpToggleRef.current?.focus();
  };

  const toggleMcp = async () => {
    if (mcpText !== null) return closeMcp();
    setMcpSaved(false);
    const text = await loadMcpConfig();
    if (text !== null) setMcpText(text);
  };

  const account = [status?.email, status?.subscriptionType].filter(Boolean).join(' · ');

  return (
    <div className="px-4 py-3 border-b border-slate-700/50 space-y-2">
      <div className="flex items-center gap-2">
        <span className="text-xs text-teal-300">Profile</span>
        <span className="flex-1 min-w-0 truncate text-sm text-white" title={current?.name}>
          {current?.name}
        </span>
        <button
          onClick={toggleNew}
          // Its form would take the place of a delete question whose delete runs.
          disabled={deleting}
          className="text-teal-400 hover:text-white hover:bg-slate-700/50 rounded-lg p-1.5 transition-all cursor-pointer"
          title="New profile"
          aria-label="New profile"
          aria-expanded={showNew}
        >
          <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 4v16m8-8H4" />
          </svg>
        </button>
      </div>

      {other && (
        <div className="flex items-center gap-2">
          <select
            aria-label="Other profile"
            value={other.id}
            onChange={(e) => setPicked(e.target.value)}
            className={field}
          >
            {others.map((profile) => (
              <option key={profile.id} value={profile.id}>
                {profile.name}
              </option>
            ))}
          </select>
          <button type="button" onClick={() => open(other.id)} className={`${smallButton} shrink-0`}>
            Open window
          </button>
        </div>
      )}

      {showNew && (
        <form onSubmit={handleCreate} className="space-y-2">
          <input
            aria-label="Profile name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Profile name"
            className={field}
            autoFocus
          />
          <select
            aria-label="Sign-in method"
            value={authKind}
            onChange={(e) => setAuthKind(e.target.value as AuthKind)}
            className={field}
          >
            <option value="subscription">Claude subscription</option>
            <option value="api_key">API key</option>
          </select>
          {authKind === 'api_key' && (
            <input
              aria-label="API key"
              type="password"
              value={newKey}
              onChange={(e) => setNewKey(e.target.value)}
              placeholder="sk-ant-..."
              className={field}
            />
          )}
          <button type="submit" disabled={isBusy || !name.trim()} className={smallButton}>
            Create profile
          </button>
        </form>
      )}

      {current && !showNew && (
        <div className="text-xs text-teal-300 space-y-2">
          {current.auth_kind === 'subscription' ? (
            <div className="flex items-center justify-between gap-2">
              <span className="truncate" title={account}>
                {!status ? 'Checking login…' : status.loggedIn ? account || 'Logged in' : 'Not logged in'}
              </span>
              {status && !status.loggedIn && (
                <button onClick={login} disabled={isBusy} className={smallButton}>
                  {isBusy ? 'Waiting for browser…' : 'Log in'}
                </button>
              )}
            </div>
          ) : (
            <form onSubmit={handleSaveKey} className="space-y-2">
              <span>{!status ? 'Checking key…' : status.loggedIn ? 'API key saved' : 'No API key yet'}</span>
              <div className="flex items-center gap-2">
                <input
                  aria-label={status?.loggedIn ? 'Replace API key' : 'API key'}
                  type="password"
                  value={apiKey}
                  onChange={(e) => setApiKeyInput(e.target.value)}
                  placeholder={status?.loggedIn ? 'Replace key' : 'sk-ant-...'}
                  className={field}
                />
                <button type="submit" disabled={isBusy || !apiKey.trim()} className={smallButton}>
                  Save
                </button>
              </div>
            </form>
          )}

          <div className="flex items-center justify-between gap-2">
            <button
              ref={mcpToggleRef}
              type="button"
              onClick={toggleMcp}
              disabled={isBusy}
              aria-expanded={mcpText !== null}
              className={smallButton}
            >
              MCP servers
            </button>
            {profiles.length > 1 && (
              <button
                ref={deleteToggleRef}
                onClick={() => (confirmDelete ? cancelDelete() : setConfirmDelete(true))}
                aria-disabled={deleting}
                aria-expanded={confirmDelete}
                className="text-teal-500 hover:text-red-300 cursor-pointer transition-colors aria-disabled:opacity-50 aria-disabled:cursor-default"
              >
                Delete profile
              </button>
            )}
          </div>
          {mcpText !== null && (
            <>
              {/* The profile block sits outside the sidebar's scrolling part, so only the helper
                  text is capped: the editor and the buttons stay in view. */}
              <p className="max-h-16 overflow-y-auto">
                Each server is a command the CLI runs on this machine, started again for every message.
                Use full paths, also in arguments: an app opened from Finder has a short PATH, and
                servers start in an app folder, not in the chat's project folder. Servers load only
                in chats that have a project folder.
              </p>
              <textarea
                aria-label="MCP servers JSON"
                value={mcpText}
                onChange={(e) => {
                  setMcpText(e.target.value);
                  setMcpSaved(false);
                }}
                disabled={isBusy}
                spellCheck={false}
                autoCorrect="off"
                wrap="off"
                rows={4}
                className="w-full px-2 py-1.5 bg-slate-800 text-white rounded-lg border border-teal-600 focus:outline-none focus:ring-2 focus:ring-teal-400 font-mono text-xs resize-y"
              />
              <div className="flex items-center gap-2">
                <button type="button" onClick={() => saveMcp(mcpText)} disabled={isBusy} className={smallButton}>
                  Save MCP servers
                </button>
                <button type="button" onClick={closeMcp} disabled={isBusy} className={smallButton}>
                  Close
                </button>
                <span role="status">{mcpSaved ? 'Saved' : null}</span>
              </div>
              {mcpError && (
                <p role="alert" className="text-red-300 break-words">
                  {mcpError}
                </p>
              )}
            </>
          )}

          {profiles.length > 1 && confirmDelete && (
            // Read out with the button the focus lands on. Escape is the same as Cancel.
            <div
              role="group"
              aria-labelledby={deleteQuestionId}
              onKeyDown={(e) => e.key === 'Escape' && cancelDelete()}
              className="flex flex-wrap items-center gap-2"
            >
              <span id={deleteQuestionId} className="w-full text-red-300 break-words">
                Delete "{current.name}" and its chats?
              </span>
              <button onClick={handleDelete} disabled={isBusy} className={smallButton}>
                {deleting ? 'Deleting…' : 'Delete'}
              </button>
              {/* The focus starts on the answer that changes nothing. */}
              {/* Marked, not disabled, while the delete runs: a disabled button gives up the focus. */}
              <button
                autoFocus
                onClick={cancelDelete}
                aria-disabled={deleting}
                className={`${smallButton} aria-disabled:opacity-50 aria-disabled:cursor-default`}
              >
                Cancel
              </button>
            </div>
          )}
        </div>
      )}

      {error && (
        <p role="alert" className="text-xs text-red-300 break-words">
          {error}
        </p>
      )}
    </div>
  );
}
