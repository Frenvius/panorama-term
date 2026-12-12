import type { ChatQuestion } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import styles from './styles.module.scss';

interface QuestionBlockProps {
  requestId: string;
  questions: ChatQuestion[];
  resolved: boolean;
  answers: Record<string, string[]> | undefined;
  onAnswer: (requestId: string, answers: Record<string, string[]>) => void;
}

const QuestionBlock = ({ requestId, questions, resolved, answers, onAnswer }: QuestionBlockProps) => {
  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const [selections, setSelections] = React.useState<string[][]>(() => questions.map(() => []));
  const [otherTexts, setOtherTexts] = React.useState<string[]>(() => questions.map(() => ''));
  const [active, setActive] = React.useState(0);
  const [cursor, setCursor] = React.useState(0);

  React.useEffect(() => {
    if (resolved) return;
    const focused = document.activeElement;
    if (focused !== null && focused !== document.body) {
      if (!rootRef.current?.parentElement?.contains(focused)) return;
      if (focused instanceof HTMLInputElement || focused instanceof HTMLTextAreaElement) return;
      if (focused.closest('[data-chat-composer]')) return;
      if ((focused as HTMLElement).isContentEditable) return;
    }
    rootRef.current?.focus();
  }, [resolved]);

  const pickOption = (questionIndex: number, label: string) => {
    const question = questions[questionIndex];
    if (!question) return;
    setActive(questionIndex);
    setSelections((prev) => {
      const next = prev.map((list) => [...list]);
      const list = next[questionIndex] ?? [];
      const at = list.indexOf(label);
      if (question.multi_select) {
        if (at >= 0) list.splice(at, 1);
        else list.push(label);
      } else {
        next[questionIndex] = at >= 0 && list.length === 1 ? [] : [label];
      }
      return next;
    });
  };

  const toggleCursorOption = () => {
    const question = questions[active];
    const option = question?.options?.[cursor];
    if (!question?.multi_select || !option) return;
    pickOption(active, option.label);
  };

  const submit = () => {
    const result: Record<string, string[]> = {};
    questions.forEach((question, index) => {
      const labels = [...(selections[index] ?? [])];
      const other = (otherTexts[index] ?? '').trim();
      if (other) labels.push(other);
      result[question.question] = labels;
    });
    onAnswer(requestId, result);
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (resolved) return;
    const key = e.key;
    if (e.target instanceof HTMLInputElement && key !== 'Enter') return;
    if (key >= '1' && key <= '9') {
      const option = questions[active]?.options?.[Number(key) - 1];
      if (!option) return;
      e.preventDefault();
      e.stopPropagation();
      pickOption(active, option.label);
      return;
    }
    if (key === ' ') {
      e.preventDefault();
      e.stopPropagation();
      toggleCursorOption();
      return;
    }
    if (key === 'ArrowUp' || key === 'ArrowDown') {
      const options = questions[active]?.options ?? [];
      if (options.length === 0) return;
      e.preventDefault();
      e.stopPropagation();
      const delta = key === 'ArrowUp' ? -1 : 1;
      setCursor((prev) => (prev + delta + options.length) % options.length);
      return;
    }
    if (key === 'Enter') {
      e.preventDefault();
      e.stopPropagation();
      submit();
    }
  };

  const setOtherText = (questionIndex: number, value: string) => {
    setOtherTexts((prev) => prev.map((text, index) => (index === questionIndex ? value : text)));
  };

  const resolvedAnswers = React.useMemo(() => {
    if (!resolved || !answers) return null;
    return questions.map((question) => ({ question: question.question, labels: answers[question.question] ?? [] }));
  }, [resolved, answers, questions]);

  return (
    <div ref={rootRef} tabIndex={resolved ? -1 : 0} className={styles.question} onKeyDown={handleKeyDown}>
      {questions.map((question, index) => (
        <div
          key={index}
          className={`${styles.questionItem}${index === active && !resolved ? ` ${styles.questionItemActive}` : ''}`}
          onClick={() => setActive(index)}
        >
          {question.header && <div className={styles.header}>{question.header}</div>}
          <div className={styles.text}>{question.question}</div>
          {question.options?.map((option, optionIndex) => {
            const selected = selections[index]?.includes(option.label) ?? false;
            return (
              <button
                type="button"
                key={optionIndex}
                className={selected ? styles.optionSelected : styles.option}
                onClick={() => pickOption(index, option.label)}
              >
                <span className={styles.optionKey}>{optionIndex + 1}.</span>
                <span className={styles.optionLabel}>{option.label}</span>
                {question.multi_select && <span className={styles.optionCheck}>{selected ? '[x]' : '[ ]'}</span>}
                {option.description && <span className={styles.optionDesc}>{option.description}</span>}
              </button>
            );
          })}
          {!resolved && (
            <input
              className={styles.otherInput}
              value={otherTexts[index] ?? ''}
              onChange={(e) => setOtherText(index, e.target.value)}
              placeholder="other"
              aria-label={`other answer for ${question.question}`}
            />
          )}
        </div>
      ))}
      {!resolved && <div className={styles.hint}>1-9 pick · space toggle · enter submit</div>}
      {resolvedAnswers !== null && (
        <div className={styles.resolved}>
          {resolvedAnswers.map((entry, index) => (
            <div key={index} className={styles.resolvedItem}>
              → {entry.labels.length > 0 ? entry.labels.join(', ') : '(no answer)'}
            </div>
          ))}
        </div>
      )}
    </div>
  );
};

export default QuestionBlock;