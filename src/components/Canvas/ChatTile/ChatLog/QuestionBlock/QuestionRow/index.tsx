import type { ChatQuestion } from '~/domain/interfaces/chatSession.interface';

import { splitRecommended } from '~/usecase/util/chatFormat';

import styles from './styles.module.scss';

export interface QuestionRowActions {
  onOpen: () => void;
  onPick: (label: string) => void;
  onOtherChange: (value: string) => void;
}

interface QuestionRowProps {
  open: boolean;
  cursor: number;
  answer: string;
  otherText: string;
  selected: string[];
  question: ChatQuestion;
  actions: QuestionRowActions;
  otherRef: (el: HTMLInputElement | null) => void;
}

const QuestionRow = ({ open, cursor, answer, otherText, selected, question, actions, otherRef }: QuestionRowProps) => {
  const rowClass = [styles.row, open ? styles.rowOpen : '', answer && !open ? styles.rowDone : ''].filter(Boolean).join(' ');
  const otherClass = otherText.trim() ? `${styles.other} ${styles.otherFilled}` : styles.other;

  return (
    <div className={rowClass}>
      <button type="button" className={styles.summary} aria-expanded={open} onClick={actions.onOpen}>
        <span className={styles.tag}>{question.header}</span>
        <span className={styles.questionText}>{question.question}</span>
        {!open && answer && (
          <span className={styles.answer}>
            <span className={styles.answerCheck}>✓</span>
            <span className={styles.answerText}>{answer}</span>
          </span>
        )}
        <span className={styles.chevron}>▶</span>
      </button>
      {open && (
        <div className={styles.options}>
          {question.options?.map((option, index) => {
            const { text, recommended } = splitRecommended(option.label);
            const isSelected = selected.includes(option.label);
            const optionClass = [styles.option, isSelected ? styles.optionSelected : '', index === cursor ? styles.optionCursor : '']
              .filter(Boolean)
              .join(' ');
            return (
              <button type="button" key={option.label} className={optionClass} onClick={() => actions.onPick(option.label)}>
                <span className={styles.key}>{index + 1}</span>
                <span className={styles.optionBody}>
                  <span className={styles.optionLabel}>
                    {text}
                    {recommended && <span className={styles.recommended}>Recommended</span>}
                  </span>
                  {option.description && <span className={styles.optionDesc}>{option.description}</span>}
                </span>
              </button>
            );
          })}
          <label className={otherClass}>
            <span className={styles.otherKey}>0</span>
            <input
              ref={otherRef}
              value={otherText}
              className={styles.otherInput}
              placeholder="Other answer..."
              aria-label={`other answer for ${question.question}`}
              onChange={(e) => actions.onOtherChange(e.target.value)}
            />
          </label>
        </div>
      )}
    </div>
  );
};

export default QuestionRow;
