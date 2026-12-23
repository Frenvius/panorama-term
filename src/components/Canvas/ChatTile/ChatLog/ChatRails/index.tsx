import type { ChatFileEntry } from '~/usecase/util/chatOutline';
import type { ChatLogRow } from '~/usecase/converter/chatSession.converter';

import React from 'react';

import ChatFiles from './ChatFiles';
import styles from './styles.module.scss';
import { TODO_GLYPHS } from '../../constants';
import ScrollArea from '~/components/commons/ScrollArea';
import { turnTodos, turnRowsOf, chatPrompts } from '~/usecase/util/chatOutline';

interface ChatRailsProps {
  cwd: string;
  rows: ChatLogRow[];
  files: ChatFileEntry[];
  sessionId: string | null;
  activePromptId: string | null;
  onOpenPrompt: (promptId: string) => void;
  onVisibleChange: (visible: boolean) => void;
}

const ChatRails = ({ cwd, rows, files, sessionId, activePromptId, onOpenPrompt, onVisibleChange }: ChatRailsProps) => {
  const outlineRef = React.useRef<HTMLDivElement | null>(null);
  const activeRef = React.useRef<HTMLButtonElement | null>(null);
  const detailsRef = React.useRef<HTMLDivElement | null>(null);
  const prompts = React.useMemo(() => chatPrompts(rows), [rows]);
  const activeId = activePromptId ?? prompts[prompts.length - 1]?.id ?? null;
  const turnRows = React.useMemo(() => turnRowsOf(rows, activeId), [rows, activeId]);
  const todos = turnTodos(turnRows);
  const hasPrompts = prompts.length > 0;

  // A container query hides the rail in narrow chats, so only its size tells whether it shows.
  React.useLayoutEffect(() => {
    const details = detailsRef.current;
    if (!hasPrompts || !details) return;
    const report = () => onVisibleChange(details.offsetWidth > 0);
    report();
    const observer = new ResizeObserver(report);
    observer.observe(details);
    return () => {
      observer.disconnect();
      onVisibleChange(false);
    };
  }, [hasPrompts, onVisibleChange]);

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
      {hasPrompts && (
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
      {hasPrompts && (
        <div ref={detailsRef} role="complementary" aria-label="Files and tasks" className={`${styles.rail} ${styles.details}`} data-chat-rail="">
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
