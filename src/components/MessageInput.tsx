import { useState, useRef, useEffect } from 'react';
import { useChatsStore } from '../store/chats';
import { useProjectsStore } from '../store/projects';
import type { Effort, PermissionMode } from '../lib/types';
import { projectFolder } from '../lib/utils';

const MODELS = [
  // CLI aliases: each resolves to the newest model of its family.
  { id: 'sonnet', name: 'Sonnet' },
  { id: 'opus', name: 'Opus' },
  { id: 'haiku', name: 'Haiku' },
];

const EFFORTS: { id?: Effort; name: string }[] = [
  // No id: the CLI picks the level.
  { name: 'Default' },
  { id: 'low', name: 'Low' },
  { id: 'medium', name: 'Medium' },
  { id: 'high', name: 'High' },
  { id: 'xhigh', name: 'XHigh' },
  { id: 'max', name: 'Max' },
];

// Buttons, not a <select>: three choices fit, and all of them stay visible.
const PERMISSION_MODES: { id: PermissionMode; name: string; title: string }[] = [
  { id: 'manual', name: 'Ask', title: 'Ask before changing files or running commands' },
  { id: 'acceptEdits', name: 'Accept edits', title: 'Edit files in the folder without asking. Commands still ask.' },
  { id: 'plan', name: 'Plan', title: 'Read and plan only. No changes.' },
];

interface AttachedFile {
  id: string;
  dataUrl: string;
  file: File;
  type: 'image' | 'document' | 'text';
  textContent?: string;
}

export default function MessageInput() {
  const [input, setInput] = useState('');
  const [openMenu, setOpenMenu] = useState<'model' | 'effort' | null>(null);
  const [attachedFiles, setAttachedFiles] = useState<AttachedFile[]>([]);
  const { currentChat, sendMessage, isSending, setPermissionMode } = useChatsStore();
  const { currentProject } = useProjectsStore();
  const [selectedModel, setSelectedModel] = useState(MODELS[0]);
  const [selectedEffort, setSelectedEffort] = useState(EFFORTS[0]);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  // Focus goes back to the button that opened a menu once an option is picked.
  const effortTriggerRef = useRef<HTMLButtonElement>(null);
  const modelTriggerRef = useRef<HTMLButtonElement>(null);

  const adjustHeight = () => {
    const textarea = textareaRef.current;
    if (textarea) {
      textarea.style.height = 'auto';
      textarea.style.height = Math.min(textarea.scrollHeight, 200) + 'px';
    }
  };

  useEffect(() => {
    adjustHeight();
  }, [input]);

  useEffect(() => {
    if (currentChat && textareaRef.current) {
      textareaRef.current.focus();
    }
    // The id, not the object: a new title replaces the object and must not move the focus.
  }, [currentChat?.id]);

  const isImageFile = (file: File) => file.type.startsWith('image/');
  const isDocumentFile = (file: File) => {
    // API only supports PDF for document type
    return file.type === 'application/pdf' || file.name.toLowerCase().endsWith('.pdf');
  };
  const isTextFile = (file: File) => {
    const textTypes = ['text/plain', 'text/markdown', 'text/csv', 'text/html', 'application/json'];
    const textExtensions = ['.txt', '.md', '.csv', '.html', '.json', '.js', '.ts', '.tsx', '.jsx', '.css', '.py', '.java', '.c', '.cpp', '.rs', '.go'];
    return textTypes.includes(file.type) || textExtensions.some(ext => file.name.toLowerCase().endsWith(ext));
  };

  const handlePaste = async (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
    const items = e.clipboardData.items;

    for (let i = 0; i < items.length; i++) {
      if (items[i].type.startsWith('image/')) {
        e.preventDefault();
        const file = items[i].getAsFile();
        if (file) {
          addFile(file);
        }
      }
    }
  };

  const handleFileSelect = (e: React.ChangeEvent<HTMLInputElement>) => {
    const files = e.target.files;
    if (files) {
      Array.from(files).forEach(file => addFile(file));
    }
    // Reset input
    if (fileInputRef.current) {
      fileInputRef.current.value = '';
    }
  };

  const addFile = (file: File) => {
    // Check if image
    if (isImageFile(file)) {
      if (file.size > 5 * 1024 * 1024) {
        alert('Image must be under 5MB');
        return;
      }
      const reader = new FileReader();
      reader.onload = (event) => {
        const dataUrl = event.target?.result as string;
        setAttachedFiles(prev => [...prev, {
          id: Math.random().toString(36).substr(2, 9),
          dataUrl,
          file,
          type: 'image'
        }]);
      };
      reader.readAsDataURL(file);
    }
    // Check if document (PDF only)
    else if (isDocumentFile(file)) {
      if (file.size > 32 * 1024 * 1024) {
        alert('PDF must be under 32MB');
        return;
      }
      const reader = new FileReader();
      reader.onload = (event) => {
        const dataUrl = event.target?.result as string;
        setAttachedFiles(prev => [...prev, {
          id: Math.random().toString(36).substr(2, 9),
          dataUrl,
          file,
          type: 'document'
        }]);
      };
      reader.readAsDataURL(file);
    }
    // Check if text file
    else if (isTextFile(file)) {
      if (file.size > 1 * 1024 * 1024) {
        alert('Text file must be under 1MB');
        return;
      }
      const reader = new FileReader();
      reader.onload = (event) => {
        const textContent = event.target?.result as string;
        // Create a data URL for preview (not sent to API)
        const blob = new Blob([textContent], { type: 'text/plain' });
        const dataUrl = URL.createObjectURL(blob);
        setAttachedFiles(prev => [...prev, {
          id: Math.random().toString(36).substr(2, 9),
          dataUrl,
          file,
          type: 'text',
          textContent
        }]);
      };
      reader.readAsText(file);
    } else {
      alert('Unsupported file type. Supported: Images (JPEG, PNG, GIF, WebP), PDF documents, and text files (TXT, MD, CSV, HTML, JSON, code files)');
    }
  };

  const removeFile = (id: string) => {
    setAttachedFiles(prev => prev.filter(f => f.id !== id));
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if ((!input.trim() && attachedFiles.length === 0) || !currentChat || isSending) return;

    let messageContent = input.trim();

    // Add text file contents to message
    const textFiles = attachedFiles.filter(f => f.type === 'text');
    if (textFiles.length > 0) {
      const textFilesContent = textFiles
        .map(f => `\n\n---\nFile: ${f.file.name}\n\`\`\`\n${f.textContent}\n\`\`\``)
        .join('\n');
      messageContent = messageContent + textFilesContent;
    }

    const images = attachedFiles
      .filter(f => f.type === 'image')
      .map(f => ({
        data: f.dataUrl.split(',')[1],
        media_type: f.file.type
      }));

    const documents = attachedFiles
      .filter(f => f.type === 'document')
      .map(f => ({
        data: f.dataUrl.split(',')[1],
        media_type: f.file.type,
        name: f.file.name
      }));

    setInput('');
    setAttachedFiles([]);

    // Reset textarea height and blur
    if (textareaRef.current) {
      textareaRef.current.style.height = '56px';
      textareaRef.current.blur();
    }

    await sendMessage(messageContent, currentProject?.id, selectedModel.id, images, selectedEffort.id, documents);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      handleSubmit(e);
    }
  };

  return (
    <form onSubmit={handleSubmit} className="max-w-5xl mx-auto">
        {/* Main Input Container */}
        <div className="relative shadow-lg bg-slate-950 rounded-2xl border border-slate-700/50 focus-within:border-teal-400/50 focus-within:shadow-blue-500/10 transition-all">
          {/* Textarea */}
          <textarea
            ref={textareaRef}
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={handleKeyDown}
            onPaste={handlePaste}
            placeholder={currentChat ? 'Reply to Claude...' : 'Select or create a chat first...'}
            disabled={!currentChat || isSending}
            rows={1}
            className="w-full bg-transparent text-white px-4 pt-4 pb-2 resize-none focus:outline-none disabled:opacity-50 disabled:cursor-not-allowed placeholder:text-teal-500 overflow-hidden"
            style={{ minHeight: '56px', maxHeight: '200px' }}
          />

          {/* File Previews */}
          {attachedFiles.length > 0 && (
            <div className="flex flex-wrap gap-2 px-4 pb-2">
              {attachedFiles.map((file) => (
                <div key={file.id} className="relative group">
                  {file.type === 'image' ? (
                    <img
                      src={file.dataUrl}
                      alt="Attached"
                      className="w-20 h-20 object-cover rounded-lg border border-teal-600"
                    />
                  ) : file.type === 'text' ? (
                    <div className="w-20 h-20 flex flex-col items-center justify-center rounded-lg border border-teal-500/50 bg-green-900/20 p-2">
                      <svg className="w-8 h-8 text-teal-300 mb-1" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M9 12h6m-6 4h6m2 5H7a2 2 0 01-2-2V5a2 2 0 012-2h5.586a1 1 0 01.707.293l5.414 5.414a1 1 0 01.293.707V19a2 2 0 01-2 2z" />
                      </svg>
                      <span className="text-xs text-teal-300 text-center truncate w-full">
                        {file.file.name.split('.').pop()?.toUpperCase()}
                      </span>
                    </div>
                  ) : (
                    <div className="w-20 h-20 flex flex-col items-center justify-center rounded-lg border border-teal-600 bg-slate-800/50 p-2">
                      <svg className="w-8 h-8 text-teal-300 mb-1" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M9 12h6m-6 4h6m2 5H7a2 2 0 01-2-2V5a2 2 0 012-2h5.586a1 1 0 01.707.293l5.414 5.414a1 1 0 01.293.707V19a2 2 0 01-2 2z" />
                      </svg>
                      <span className="text-xs text-teal-400 text-center truncate w-full">
                        {file.file.name.split('.').pop()?.toUpperCase()}
                      </span>
                    </div>
                  )}
                  <button
                    type="button"
                    onClick={() => removeFile(file.id)}
                    className="absolute -top-2 -right-2 w-5 h-5 bg-red-500 hover:bg-red-600 text-white rounded-full flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity cursor-pointer"
                  >
                    <svg className="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
                    </svg>
                  </button>
                </div>
              ))}
            </div>
          )}

          {/* Bottom Bar */}
          <div className="flex flex-wrap items-center justify-between gap-y-2 px-4 pb-3 pt-1">
            {/* Left Side - Attach File + Permission Mode */}
            <div className="flex items-center gap-2">
              <input
                ref={fileInputRef}
                type="file"
                onChange={handleFileSelect}
                accept="image/*,.pdf,.txt,.md,.csv,.html,.json,.js,.ts,.tsx,.jsx,.css,.py,.java,.c,.cpp,.rs,.go"
                multiple
                className="hidden"
              />
              <button
                type="button"
                onClick={() => fileInputRef.current?.click()}
                disabled={!currentChat || isSending}
                className="p-1.5 rounded-lg transition-colors cursor-pointer text-teal-500 hover:text-teal-400 hover:bg-slate-800/50 disabled:opacity-50 disabled:cursor-not-allowed"
                title="Attach file"
              >
                <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M15.172 7l-6.586 6.586a2 2 0 102.828 2.828l6.414-6.586a4 4 0 00-5.656-5.656l-6.415 6.585a6 6 0 108.486 8.486L20.5 13" />
                </svg>
              </button>
              {currentChat?.cwd && (
                <div role="group" aria-label="Permission mode" className="flex items-center gap-1 ml-2" title={`Tools work in ${currentChat.cwd}`}>
                  {PERMISSION_MODES.map((mode) => (
                    <button
                      key={mode.id}
                      type="button"
                      title={mode.title}
                      aria-pressed={currentChat.permission_mode === mode.id}
                      disabled={isSending}
                      onClick={() => {
                        setPermissionMode(mode.id);
                        // Back to the draft: the click took the focus.
                        textareaRef.current?.focus();
                      }}
                      className={`px-2 py-1 text-xs font-medium rounded-lg transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed ${
                        currentChat.permission_mode === mode.id
                          ? 'bg-teal-500/20 text-teal-300'
                          : 'text-teal-500 hover:text-teal-400 hover:bg-slate-800/50'
                      }`}
                    >
                      {mode.name}
                    </button>
                  ))}
                </div>
              )}
              {currentChat && !currentChat.cwd && projectFolder(currentProject) && (
                <span className="text-xs text-orange-300 ml-2">
                  This chat started without a folder. Start a new chat to use tools.
                </span>
              )}
            </div>

            {/* Right Side - Effort + Model Selector + Send Button */}
            <div className="flex items-center gap-2 ml-auto whitespace-nowrap shrink-0">
              {/* Effort Selector */}
              <div className="relative">
                <button
                  ref={effortTriggerRef}
                  type="button"
                  aria-expanded={openMenu === 'effort'}
                  onClick={() => setOpenMenu(openMenu === 'effort' ? null : 'effort')}
                  className="px-3 py-1.5 text-sm font-medium text-teal-300 hover:text-white bg-slate-800/50 hover:bg-slate-800 rounded-lg transition-colors flex items-center gap-2 cursor-pointer"
                >
                  <span>Effort: {selectedEffort.name}</span>
                  <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M19 9l-7 7-7-7" />
                  </svg>
                </button>

                {openMenu === 'effort' && (
                  <div role="group" aria-label="Effort" className="absolute bottom-full right-0 mb-2 w-48 flex flex-col bg-slate-800 border border-slate-700 rounded-xl shadow-2xl overflow-hidden">
                    {EFFORTS.map((effort) => (
                      <button
                        key={effort.name}
                        type="button"
                        aria-pressed={selectedEffort.name === effort.name}
                        onClick={() => {
                          setSelectedEffort(effort);
                          setOpenMenu(null);
                          effortTriggerRef.current?.focus();
                        }}
                        className={`w-full text-left px-4 py-2.5 text-sm transition-colors cursor-pointer ${
                          selectedEffort.name === effort.name
                            ? 'bg-teal-500/20 text-teal-300'
                            : 'text-teal-300 hover:bg-slate-700/50 hover:text-white'
                        }`}
                      >
                        {effort.name}
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {/* Model Selector */}
              <div className="relative">
                <button
                  ref={modelTriggerRef}
                  type="button"
                  aria-expanded={openMenu === 'model'}
                  onClick={() => setOpenMenu(openMenu === 'model' ? null : 'model')}
                  className="px-3 py-1.5 text-sm font-medium text-teal-300 hover:text-white bg-slate-800/50 hover:bg-slate-800 rounded-lg transition-colors flex items-center gap-2 cursor-pointer"
                >
                  <span>{selectedModel.name}</span>
                  <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M19 9l-7 7-7-7" />
                  </svg>
                </button>

                {/* Dropdown */}
                {openMenu === 'model' && (
                  <div role="group" aria-label="Model" className="absolute bottom-full right-0 mb-2 w-48 flex flex-col bg-slate-800 border border-slate-700 rounded-xl shadow-2xl overflow-hidden">
                    {MODELS.map((model) => (
                      <button
                        key={model.id}
                        type="button"
                        aria-pressed={selectedModel.id === model.id}
                        onClick={() => {
                          setSelectedModel(model);
                          setOpenMenu(null);
                          modelTriggerRef.current?.focus();
                        }}
                        className={`w-full text-left px-4 py-2.5 text-sm transition-colors cursor-pointer ${
                          selectedModel.id === model.id
                            ? 'bg-teal-500/20 text-teal-300'
                            : 'text-teal-300 hover:bg-slate-700/50 hover:text-white'
                        }`}
                      >
                        {model.name}
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {/* Send Button */}
              <button
                type="submit"
                disabled={!currentChat || !input.trim() || isSending}
                className={`p-2 text-white rounded-lg transition-all ${
                  !currentChat || !input.trim() || isSending
                    ? 'bg-slate-800 opacity-50 cursor-not-allowed'
                    : 'bg-gradient-to-r from-teal-500 to-orange-500 hover:from-teal-400 hover:to-orange-400 shadow-lg shadow-blue-900/30 cursor-pointer'
                }`}
                title="Send message"
              >
                {isSending ? (
                  <svg className="animate-spin h-5 w-5" fill="none" viewBox="0 0 24 24">
                    <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4"></circle>
                    <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"></path>
                  </svg>
                ) : (
                  <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M5 10l7-7m0 0l7 7m-7-7v18" />
                  </svg>
                )}
              </button>
            </div>
          </div>
        </div>
      </form>
  );
}
