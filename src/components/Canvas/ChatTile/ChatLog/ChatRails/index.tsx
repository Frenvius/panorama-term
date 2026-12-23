import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import React from 'react';

import ChatFiles from './ChatFiles';
import styles from './styles.module.scss';
import { TODO_GLYPHS } from '../../constants';
import ScrollArea from '~/components/commons/ScrollArea';
import { useChatFiles } from '~/usecase/hooks/useChatFiles';
import { turnTodos, turnRowsOf, chatPrompts } from '~/usecase/util/chatOutline';

interface ChatRailsProps {
  cwd: string;
  rows: ChatLogRow[];
  sessionId: string | null;
  activePromptId: string | null;
  onOpenPrompt: (promptId: string) => void;
}

const ChatRails = ({ cwd, rows, sessionId, activePromptId, onOpenPrompt }: ChatRailsProps) => {
  const outlineRef = React.useRef<HTMLDivElement | null>(null);
  const activeRef = React.useRef<HTMLButtonElement | null>(null);
  const prompts = React.useMemo(() => chatPrompts(rows), [rows]);
  const activeId = activePromptId ?? prompts[prompts.length - 1]?.id ?? null;
  const turnRows = React.useMemo(() => turnRowsOf(rows, activeId), [rows, activeId]);
  const files = useChatFiles(sessionId, rows, cwd);
  const todos = turnTodos(turnRows);

  React.useEffect(() => {
    const outline = outlineRef.current;
    const entry = activeRef.current;
    if (!outline || !entry) return;
    const top = entry.offsetTop;
    const bottom = top + entry.offsetHeight;
    if (top < outline.scrollTop) outline.scrollTop = top;
    else if (bottom > outline.scrollTop + outline.clientHeight) outline.scrollTop = bottom - outline.clientHeight;
  }, [activeId]);

  return (
    <>
      {prompts.length > 0 && (
        <ScrollArea ref={outlineRef} role="navigation" aria-label="Messages in this conversation" className={`${styles.rail} ${styles.outline}`} data-chat-rail="">
          <h3 className={styles.title}>In this conversation</h3>
          {prompts.map((prompt) => (
            <button
              key={prompt.id}
              type="button"
              title={prompt.text}
              className={styles.prompt}
              onClick={() => onOpenPrompt(prompt.id)}
              ref={prompt.id === activeId ? activeRef : undefined}
              aria-current={prompt.id === activeId ? 'location' : undefined}
            >
              <span className={styles.tick} />
              <span className={styles.promptText}>{prompt.text}</span>
            </button>
          ))}
        </ScrollArea>
      )}
      {prompts.length > 0 && (
        <div role="complementary" aria-label="Files and tasks" className={`${styles.rail} ${styles.details}`} data-chat-rail="">
          <ChatFiles cwd={cwd} files={files} sessionId={sessionId} />
          {todos.length > 0 && (
            <section className={`${styles.section} ${styles.tasks}`}>
              <h3 className={styles.title}>Tasks</h3>
              <ScrollArea className={styles.list}>
                {todos.map((todo, index) => (
                  <div key={index} className={styles.todo} data-status={todo.status}>
                    <span className={styles.glyph}>{TODO_GLYPHS[todo.status]}</span>
                    <span className={styles.todoText}>{todo.text}</span>
                  </div>
                ))}
              </ScrollArea>
            </section>
          )}
        </div>
      )}
    </>
  );
};

export default ChatRails;
