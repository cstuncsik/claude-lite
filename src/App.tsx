import { useEffect } from 'react';
import Sidebar from './components/Sidebar';
import ChatView from './components/ChatView';
import { onProfilesChanged, onStreamChunk } from './lib/tauri';
import { useChatsStore } from './store/chats';
import { useProfilesStore } from './store/profiles';
import './App.css';

function App() {
  const { handleStreamChunk } = useChatsStore();

  useEffect(() => {
    const listeners = [
      onStreamChunk(handleStreamChunk),
      // Any window created or deleted a profile.
      onProfilesChanged(useProfilesStore.getState().loadProfiles),
    ];

    // Without them this window shows no answer as it streams, and no other window's new profile.
    Promise.all(listeners).catch((error) =>
      useProfilesStore.setState({ error: `This window gets no updates: ${error}` }),
    );

    return () => listeners.forEach((unlisten) => unlisten.then((fn) => fn(), () => {}));
  }, []);

  return (
    <div className="flex h-full bg-linear-to-t from-teal-950 to-slate-900 text-white overflow-hidden">
      <Sidebar />
      <div className="flex-1 flex flex-col min-w-0 min-h-full overflow-hidden">
        <ChatView />
      </div>
    </div>
  );
}

export default App;
