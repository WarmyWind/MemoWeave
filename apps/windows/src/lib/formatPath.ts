export function splitSourcePath(label: string): { folder: string; name: string } {
  const trimmed = label.trim();
  const sep = Math.max(trimmed.lastIndexOf('\\'), trimmed.lastIndexOf('/'));
  if (sep <= 0 || sep >= trimmed.length - 1) return { folder: '', name: trimmed };
  return {
    folder: trimmed.slice(0, sep),
    name: trimmed.slice(sep + 1),
  };
}
