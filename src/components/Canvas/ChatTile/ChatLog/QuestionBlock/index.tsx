import type { QuestionRowActions } from './QuestionRow';
import type { ChatQuestion } from '~/domain/interfaces/chatSession.interface';

import React from 'react';

import QuestionRow from './QuestionRow';
import styles from './styles.module.scss';
import { splitRecommended } from '~/usecase/util/chatFormat';

interface QuestionBlockProps {
  requestId: string;
  resolved: boolean;
  questions: ChatQuestion[];
  answers: Record<string, string[]> | undefined;
  onAnswer: (requestId: string, answers: Record<string, string[]>) => void;
}

const QuestionBlock = ({ requestId, questions, resolved, answers, onAnswer }: QuestionBlockProps) => {
  const submittedRef = React.useRef(false);
  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const otherRefs = React.useRef<(HTMLInputElement | null)[]>([]);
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
    rootRef.current?.focus({ preventScroll: true });
  }, [resolved]);

  const answerOf = (index: number, picked = selections, typed = otherTexts) => {
    const labels = [...(picked[index] ?? [])];
    const other = (typed[index] ?? '').trim();
    if (other) labels.push(other);
    return labels;
  };

  const displayAnswer = (labels: string[]) => labels.map((label) => splitRecommended(label).text).join(', ');

  const remaining = questions.filter((_, index) => answerOf(index).length === 0).length;
  const answeredCount = questions.length - remaining;

  const openQuestion = (index: number) => {
    const next = (index + questions.length) % questions.length;
    const firstPicked = questions[next]?.options?.findIndex((option) => selections[next]?.includes(option.label)) ?? -1;
    setActive(next);
    setCursor(Math.max(0, firstPicked));
  };

  const openNextUnanswered = (from: number, picked: string[][], typed: string[]) => {
    const order = questions.map((_, offset) => (from + 1 + offset) % questions.length);
    const next = order.find((index) => index !== from && answerOf(index, picked, typed).length === 0);
    if (next !== undefined) openQuestion(next);
  };

  const pickOption = (questionIndex: number, label: string) => {
    const question = questions[questionIndex];
    if (!question) return;
    const next = selections.map((list) => [...list]);
    const list = next[questionIndex] ?? [];
    const at = list.indexOf(label);
    if (question.multi_select) {
      if (at >= 0) list.splice(at, 1);
      else list.push(label);
      next[questionIndex] = list;
    } else {
      next[questionIndex] = at >= 0 ? [] : [label];
    }
    const typed = question.multi_select ? otherTexts : otherTexts.map((text, index) => (index === questionIndex ? '' : text));
    setSelections(next);
    setOtherTexts(typed);
    setActive(questionIndex);
    setCursor(Math.max(0, question.options?.findIndex((option) => option.label === label) ?? 0));
    if (!question.multi_select && at < 0) openNextUnanswered(questionIndex, next, typed);
  };

  const setOtherText = (questionIndex: number, value: string) => {
    setOtherTexts((prev) => prev.map((text, index) => (index === questionIndex ? value : text)));
    if (value.trim() && !questions[questionIndex]?.multi_select) {
      setSelections((prev) => prev.map((list, index) => (index === questionIndex ? [] : list)));
    }
  };

  const submit = () => {
    if (remaining > 0 || submittedRef.current) return;
    submittedRef.current = true;
    const result: Record<string, string[]> = {};
    questions.forEach((question, index) => {
      result[question.question] = answerOf(index);
    });
    onAnswer(requestId, result);
  };

  const advanceOrSubmit = () => {
    if (remaining === 0) {
      submit();
      return;
    }
    if (answerOf(active).length > 0) {
      openNextUnanswered(active, selections, otherTexts);
      return;
    }
    const option = questions[active]?.options?.[cursor];
    if (option) pickOption(active, option.label);
  };

  const handleInputKey = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      rootRef.current?.focus({ preventScroll: true });
      return;
    }
    if (e.key !== 'Enter' && e.key !== 'Tab') return;
    e.preventDefault();
    e.stopPropagation();
    rootRef.current?.focus({ preventScroll: true });
    if (e.key === 'Tab') openQuestion(active + (e.shiftKey ? -1 : 1));
    else advanceOrSubmit();
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (resolved) return;
    if (e.target instanceof HTMLInputElement) {
      handleInputKey(e);
      return;
    }
    const key = e.key;
    const options = questions[active]?.options ?? [];
    let handled = true;
    if (key >= '1' && key <= '9' && options[Number(key) - 1]) pickOption(active, options[Number(key) - 1].label);
    else if (key === '0') otherRefs.current[active]?.focus({ preventScroll: true });
    else if ((key === 'ArrowUp' || key === 'ArrowDown') && options.length > 0)
      setCursor((prev) => (prev + (key === 'ArrowUp' ? -1 : 1) + options.length) % options.length);
    else if (key === ' ' && options[cursor]) pickOption(active, options[cursor].label);
    else if (key === 'Tab') openQuestion(active + (e.shiftKey ? -1 : 1));
    else if (key === 'Enter') advanceOrSubmit();
    else handled = false;
    if (!handled) return;
    e.preventDefault();
    e.stopPropagation();
  };

  const rowActions = (index: number): QuestionRowActions => ({
    onOpen: () => openQuestion(index),
    onPick: (label) => pickOption(index, label),
    onOtherChange: (value) => setOtherText(index, value)
  });

  const bindOther = (index: number) => (el: HTMLInputElement | null) => {
    otherRefs.current[index] = el;
  };

  const pipClass = (index: number) =>
    [styles.pip, answerOf(index).length > 0 ? styles.pipDone : '', index === active ? styles.pipActive : ''].filter(Boolean).join(' ');

  const resolvedAnswers = React.useMemo(() => {
    if (!resolved) return null;
    return questions.map((question) => ({ header: question.header, labels: answers?.[question.question] ?? [] }));
  }, [resolved, answers, questions]);

  if (resolvedAnswers !== null) {
    return (
      <div className={`${styles.block} ${styles.blockResolved}`}>
        <div className={styles.head}>
          <span className={styles.pulse} />
          <span className={styles.title}>Answered</span>
        </div>
        <div className={styles.resolvedList}>
          {resolvedAnswers.map((entry, index) => (
            <div key={index} className={styles.resolvedItem}>
              <span className={styles.resolvedTag}>{entry.header}</span>
              <span className={styles.resolvedText}>{entry.labels.length > 0 ? displayAnswer(entry.labels) : '(no answer)'}</span>
            </div>
          ))}
        </div>
      </div>
    );
  }

  return (
    <div ref={rootRef} tabIndex={0} className={styles.block} onKeyDown={handleKeyDown}>
      <div className={styles.head}>
        <span className={styles.pulse} />
        <span className={styles.title}>Claude needs your input</span>
      </div>
      {questions.map((question, index) => (
        <QuestionRow
          key={index}
          cursor={cursor}
          question={question}
          open={index === active}
          actions={rowActions(index)}
          otherText={otherTexts[index] ?? ''}
          selected={selections[index] ?? []}
          answer={displayAnswer(answerOf(index))}
          otherRef={bindOther(index)}
        />
      ))}
      <div className={styles.foot}>
        <div className={styles.status}>
          <span>
            Question <b className={styles.position}>{active + 1}</b> of {questions.length}
          </span>
          <span className={styles.pips}>
            {questions.map((_, index) => (
              <i key={index} className={pipClass(index)} />
            ))}
          </span>
          <span>
            {answeredCount} answered · {remaining > 0 ? <em className={styles.left}>{remaining} left</em> : 'ready'}
          </span>
        </div>
        <div className={styles.hints}>
          <span>
            <span className={styles.hintKey}>1</span>pick
          </span>
          <span>
            <span className={styles.hintKey}>0</span>other
          </span>
          <span>
            <span className={styles.hintKey}>Tab</span>next
          </span>
          <span>
            <span className={styles.hintKey}>Esc</span>skip
          </span>
        </div>
        <button type="button" className={styles.send} disabled={remaining > 0} onClick={submit}>
          Send answers ⏎
        </button>
      </div>
    </div>
  );
};

export default QuestionBlock;
