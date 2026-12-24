export interface DeepGroomHintInfo {
  hasModel: boolean;
  modelName: string | null;
  hintText: string;
  confirmText: string | null;
}

export function describeDeepGroomModelHint(rawHint?: string | null): DeepGroomHintInfo {
  const hint = typeof rawHint === 'string' ? rawHint.trim() : '';
  if (!hint) {
    return {
      hasModel: false,
      modelName: null,
      hintText: '未配置模型（点击将执行本地增量梳理）',
      confirmText: null,
    };
  }
  return {
    hasModel: true,
    modelName: hint,
    hintText: `当前深度模型：${hint}`,
    confirmText: `将调用「${hint}」执行 1 次只读深度语义梳理（不修改原记录），确认继续？`,
  };
}
