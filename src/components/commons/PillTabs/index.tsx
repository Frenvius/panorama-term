import styles from './styles.module.scss';

interface PillTabOption<T extends string> {
  value: T;
  label: string;
  count?: number;
}

interface PillTabsProps<T extends string> {
  value: T;
  options: PillTabOption<T>[];
  onChange: (value: T) => void;
  className?: string;
}

const PillTabs = <T extends string,>({ value, options, onChange, className }: PillTabsProps<T>) => (
  <div role="tablist" className={className ? `${styles.bar} ${className}` : styles.bar}>
    {options.map((opt) => (
      <button
        type="button"
        role="tab"
        key={opt.value}
        className={styles.tab}
        aria-selected={value === opt.value}
        onClick={() => onChange(opt.value)}
        data-active={value === opt.value || undefined}
      >
        {opt.label}
        {Boolean(opt.count) && <span className={styles.count}>{opt.count}</span>}
      </button>
    ))}
  </div>
);

export default PillTabs;
