import * as SelectPrimitive from '@radix-ui/react-select';
import { Check, ChevronDown } from 'lucide-react';
import { cn } from '../../lib/cn';

const EMPTY_SENTINEL = '__empty__';

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

export function UiSelect({
  value,
  onValueChange,
  options,
  placeholder,
  ariaLabel,
  ariaDescribedBy,
  title,
  disabled,
  variant = 'default',
  className,
}: {
  value: string;
  onValueChange: (value: string) => void;
  options: readonly SelectOption[];
  placeholder?: string;
  ariaLabel?: string;
  ariaDescribedBy?: string;
  title?: string;
  disabled?: boolean;
  variant?: 'default' | 'ghost';
  className?: string;
}) {
  const safeValue = value === '' ? EMPTY_SENTINEL : value;
  const normalizedOptions = options.map(opt => ({
    ...opt,
    safeValue: opt.value === '' ? EMPTY_SENTINEL : opt.value,
  }));

  return (
    <SelectPrimitive.Root
      value={normalizedOptions.some(o => o.safeValue === safeValue) ? safeValue : undefined}
      onValueChange={next => onValueChange(next === EMPTY_SENTINEL ? '' : next)}
      disabled={disabled}
    >
      <SelectPrimitive.Trigger
        aria-label={ariaLabel}
        aria-describedby={ariaDescribedBy}
        title={title}
        className={cn('ui-select-trigger', variant === 'ghost' && 'is-ghost', className)}
      >
        <span className="ui-select-value">
          <SelectPrimitive.Value placeholder={placeholder} />
        </span>
        <SelectPrimitive.Icon asChild>
          <ChevronDown className="ui-select-chevron" strokeWidth={1.75} aria-hidden="true" />
        </SelectPrimitive.Icon>
      </SelectPrimitive.Trigger>
      <SelectPrimitive.Portal>
        <SelectPrimitive.Content className="ui-select-content" position="popper" sideOffset={5}>
          <SelectPrimitive.Viewport className="ui-select-viewport">
            {normalizedOptions.map(opt => (
              <SelectPrimitive.Item
                key={opt.safeValue}
                value={opt.safeValue}
                disabled={opt.disabled}
                className="ui-select-item"
              >
                <SelectPrimitive.ItemText>{opt.label}</SelectPrimitive.ItemText>
                <SelectPrimitive.ItemIndicator asChild>
                  <Check className="ui-select-check" strokeWidth={2} aria-hidden="true" />
                </SelectPrimitive.ItemIndicator>
              </SelectPrimitive.Item>
            ))}
          </SelectPrimitive.Viewport>
        </SelectPrimitive.Content>
      </SelectPrimitive.Portal>
    </SelectPrimitive.Root>
  );
}
