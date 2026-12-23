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
    // Listen for streaming chunks
    const unlisten = onStreamChunk(handleStreamChunk);

    return () => {
      unlisten.then((fn: () => void) => fn());
    };
  }, []);

  useEffect(() => {
    const unlisten = onProfilesChanged(useProfilesStore.getState().loadProfiles);

    return () => {
      unlisten.then((fn: () => void) => fn());
    };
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
