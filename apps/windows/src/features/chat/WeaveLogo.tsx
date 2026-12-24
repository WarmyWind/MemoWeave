export function WeaveLogo({ size = 20, className }: { size?: number; className?: string }) {
  return (
    <svg
      width={size}
      height={size}
      style={{ width: size, height: size }}
      viewBox="0 0 32 32"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.6"
      strokeLinecap="round"
      className={className}
      aria-hidden="true"
    >
      <path d="m7 4 20 20M4 9l19 19M4 18l10 10M18 4l10 10M25 4 5 24M28 9 9 28M28 18 18 28M14 4 4 14" />
    </svg>
  );
}
