import React from 'react';
import { Search } from 'lucide-react';

import { isAbsolutePath, cleanPastedPath } from '~/usecase/util/folderPath';

import styles from './styles.module.scss';

interface PathInputProps {
  value: string;
  completion: string;
  activeId?: string;
  onChange: (value: string) => void;
  onPastePath: (path: string) => void;
  ref: React.RefObject<HTMLInputElement | null>;
}

const PathInput = ({ ref, value, activeId, completion, onChange, onPastePath }: PathInputProps) => {
  React.useLayoutEffect(() => {
    const input = ref.current;
    if (input && input.selectionStart === input.value.length) input.scrollLeft = input.scrollWidth;
  }, [ref, value]);

  const handlePaste = (e: React.ClipboardEvent<HTMLInputElement>) => {
    const path = cleanPastedPath(e.clipboardData.getData('text'));
    if (!isAbsolutePath(path)) return;
    e.preventDefault();
    onPastePath(path);
  };

  return (
    <div className={styles.field}>
      <Search size={15} strokeWidth={1.75} className={styles.icon} />
      <div className={styles.control}>
        <span className={styles.ghost} aria-hidden>
          <span className={styles.typed}>{value}</span>
          {completion}
        </span>
        <input
          ref={ref}
          value={value}
          role="combobox"
          aria-expanded
          spellCheck={false}
          autoComplete="off"
          aria-autocomplete="both"
          aria-label="Folder path"
          className={styles.input}
          aria-controls="folder-picker-results"
          aria-activedescendant={activeId}
          placeholder="Type a project name or paste a path"
          onPaste={handlePaste}
          onChange={(e) => onChange(e.target.value)}
        />
      </div>
    </div>
  );
};

export default PathInput;
