import type { Project, ProjectSettings } from './types';

/** The folder the project's new chats work in, if one was picked. */
export function projectFolder(project: Project | null): string | null {
  try {
    return (JSON.parse(project?.settings_json ?? '{}') as ProjectSettings).folder ?? null;
  } catch {
    return null;
  }
}

export function generateChatTitle(firstMessage: string): string {
  // Take first 50 characters of the message as title
  const cleaned = firstMessage.trim().replace(/\n/g, ' ');
  if (cleaned.length <= 50) {
    return cleaned;
  }
  return cleaned.substring(0, 47) + '...';
}
