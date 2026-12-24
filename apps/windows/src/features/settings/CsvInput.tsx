import { useEffect, useState } from 'react';
import { splitCsv } from './perceptionHelpers';

export function CsvInput({
  value,
  onChange,
  placeholder,
  ariaLabel,
  disabled,
  className,
}: {
  value: string[];
  onChange: (next: string[]) => void;
  placeholder?: string;
  ariaLabel: string;
  disabled?: boolean;
  className?: string;
}) {
  const joined = value.join(', ');
  const [text, setText] = useState(joined);
  const [focused, setFocused] = useState(false);

  useEffect(() => {
    if (!focused) setText(joined);
  }, [joined, focused]);

  return (
    <input
      type="text"
      className={className}
      aria-label={ariaLabel}
      placeholder={placeholder}
      disabled={disabled}
      spellCheck={false}
      value={text}
      onFocus={() => setFocused(true)}
      onChange={e => {
        const raw = e.target.value;
        setText(raw);
        onChange(splitCsv(raw));
      }}
      onBlur={() => {
        setFocused(false);
        const parsed = splitCsv(text);
        onChange(parsed);
        setText(parsed.join(', '));
      }}
    />
  );
}
