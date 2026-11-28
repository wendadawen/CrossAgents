export type ClassifiedUsageNote = {
  text: string;
  kind: "info" | "warning";
};

/**
 * Translates legacy English usage notes emitted by older hubs into concise Chinese
 * and separates routine methodology explanations from actionable warnings.
 */
export function localizeUsageNote(raw: string): ClassifiedUsageNote {
  const note = raw.trim();

  const perRequest = /^Per request:.*?\((UTC[^)]+)\)/i.exec(note);
  if (perRequest) {
    return {
      kind: "info",
      text: `按单次请求统计（${perRequest[1]}），每次调用计入当天。`,
    };
  }
  if (/^Per request:/i.test(note)) {
    return {
      kind: "info",
      text: "按单次请求统计，每次调用计入当天。",
    };
  }
  if (/^Per session:/i.test(note)) {
    return {
      kind: "info",
      text: "部分来源无逐次时间戳，改按会话开始日统计；轮数与最大单次暂不可用。",
    };
  }
  if (/^Costs use a built-in USD price table/i.test(note)) {
    return {
      kind: "info",
      text: "API 等价按公开单价估算，缓存写入计入新输入。",
    };
  }

  const unpriced = /^(\d+)\s+model\(s\) have no known price/i.exec(note);
  if (unpriced) {
    return {
      kind: "info",
      text: `${unpriced[1]} 个模型暂无公开单价，仅统计 Token。`,
    };
  }

  const failed = /^(\d+)\s+source\(s\) could not be read/i.exec(note);
  if (failed) {
    return {
      kind: "warning",
      text: `${failed[1]} 个来源读取失败，未计入统计。`,
    };
  }
  if (/^No model call was recorded in this window\.?$/i.test(note)) {
    return {
      kind: "info",
      text: "当前时间范围内暂无调用记录。",
    };
  }

  const isWarning = /读取失败|could not be read|failed/i.test(note);
  return {
    kind: isWarning ? "warning" : "info",
    text: note,
  };
}

export function splitUsageNotes(notes: readonly string[]): {
  info: string[];
  warnings: string[];
} {
  const info: string[] = [];
  const warnings: string[] = [];
  for (const raw of notes) {
    const localized = localizeUsageNote(raw);
    if (!localized.text) continue;
    if (localized.kind === "warning") warnings.push(localized.text);
    else info.push(localized.text);
  }
  return { info, warnings };
}
