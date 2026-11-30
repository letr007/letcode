import { createEffect, createSignal } from "solid-js";

export type Locale = "zh-CN" | "en";

const STORAGE_KEY = "letcode.locale";

function detectInitialLocale(): Locale {
  try {
    const saved = window.localStorage.getItem(STORAGE_KEY);
    if (saved === "zh-CN" || saved === "en") {
      return saved;
    }
  } catch {
    // Ignore storage access errors
  }
  const nav = (navigator.language || "en").toLowerCase();
  return nav.startsWith("zh") ? "zh-CN" : "en";
}

const [locale, setLocaleSignal] = createSignal<Locale>(detectInitialLocale());

export { locale };

export function setLocale(next: Locale): void {
  setLocaleSignal(next);
  try {
    window.localStorage.setItem(STORAGE_KEY, next);
  } catch {
    // Ignore storage access errors
  }
}

export function initLocale(): void {
  createEffect(() => {
    document.documentElement.lang = locale();
  });
}

const EN = {
  "app.connecting": "Connecting to letcode…",
  "app.openSessions": "Open sessions",
  "app.settings": "Settings",
  "app.dismiss": "Dismiss",
  "app.status.connected": "Connected",
  "app.status.connecting": "Connecting",
  "app.status.reconnecting": "Reconnecting…",
  "app.status.disconnected": "Disconnected",
  "app.tokensTooltip": "Context usage: {used} / {window}",

  "login.subtitle": "Remote workspace session",
  "login.tokenLabel": "Access token",
  "login.tokenPlaceholder": "Paste token printed by letcode web",
  "login.showToken": "Show token",
  "login.hideToken": "Hide token",
  "login.signIn": "Sign in",
  "login.connecting": "Connecting…",
  "login.pairHintBefore": "Or scan / open the pairing link printed by ",
  "login.pairHintAfter": " to sign in automatically.",

  "sidebar.newSession": "New session",
  "sidebar.close": "Close sidebar",
  "sidebar.sessions": "Sessions",
  "sidebar.empty": "No saved sessions yet",
  "sidebar.archived": "Archived",
  "sidebar.rename": "Rename session",
  "sidebar.save": "Save",
  "sidebar.cancel": "Cancel",
  "sidebar.undo": "Undo",
  "sidebar.redo": "Redo",
  "sidebar.compact": "Compact",
  "sidebar.untitled": "Untitled session",

  "messages.loadEarlier": "Load earlier messages",
  "messages.loading": "Loading…",
  "messages.todos": "Tasks",
  "messages.emptyTitle": "Ready in {workspace}",
  "messages.emptySubtitle": "Ask letcode to inspect, edit, or run commands in this workspace.",
  "messages.hintEnter": "Enter to send",
  "messages.hintNewline": "Shift + Enter for newline",
  "messages.hintPaste": "Paste or attach images",
  "messages.reasoning": "Thinking",
  "messages.reasoningStreaming": "Thinking…",
  "messages.contextSummary": "Context summary",
  "messages.running": "Working…",
  "messages.compacting": "Compacting context…",
  "messages.scrollBottom": "Jump to latest",
  "messages.copy": "Copy",
  "messages.copied": "Copied",

  "todo.pending": "Pending",
  "todo.in_progress": "In progress",
  "todo.blocked": "Blocked",
  "todo.completed": "Done",
  "todo.cancelled": "Cancelled",

  "tool.status.running": "Running",
  "tool.status.success": "Done",
  "tool.status.failure": "Failed",
  "tool.status.cancelled": "Cancelled",
  "tool.arguments": "Arguments",
  "tool.output": "Output",
  "tool.showFull": "Show full output ({kb} KB)",
  "tool.empty": "No arguments or output recorded.",

  "interaction.permission": "Permission request",
  "interaction.allowOnce": "Allow once",
  "interaction.allowAlways": "Allow always",
  "interaction.deny": "Deny",
  "interaction.question": "Question",
  "interaction.subagent": "Subagent",
  "interaction.customPlaceholder": "Or type a custom answer…",
  "interaction.submit": "Submit",
  "interaction.cancel": "Cancel",
  "interaction.queued": "Queued",
  "interaction.cancelQueued": "Cancel queued prompt",

  "composer.placeholder": "Message letcode…",
  "composer.placeholderRunning": "Queue a follow-up message…",
  "composer.attach": "Attach image",
  "composer.removeAttachment": "Remove attachment",
  "composer.stop": "Stop",
  "composer.send": "Send",
  "composer.uploadFailed": "Image upload failed",

  "settings.title": "Settings",
  "settings.close": "Close",
  "settings.language": "Language",
  "settings.theme": "Appearance",
  "settings.theme.dark": "Dark",
  "settings.theme.light": "Light",
  "settings.theme.system": "System",
  "settings.model": "Model",
  "settings.reasoning": "Reasoning effort",
  "settings.permissionMode": "Permission mode",
  "settings.permission.safe": "Safe",
  "settings.permission.default": "Default",
  "settings.permission.auto": "Auto",
  "settings.permission.yolo": "Yolo",
  "settings.fastMode": "Fast mode",
  "settings.fast.off": "Off",
  "settings.fast.fast": "Fast",
  "settings.fast.ultrafast": "Ultrafast",
  "settings.pushTitle": "Web Push notifications",
  "settings.pushHint": "Notify when permissions, questions, or turns finish",
  "settings.pushDisabled": "Disabled in server config",
  "settings.pushEnabled": "Enabled",
  "settings.pushEnable": "Enable",
  "settings.signOut": "Sign out",

  "store.unexpectedError": "Unexpected error",
  "store.pairFailed": "Pairing failed. Enter access token manually.",
  "store.connectFailed": "Failed to connect to server",
  "store.authFailed": "Authentication failed",
  "store.retryBanner": "Retrying {attempt}/{max} ({delay}s)",
  "store.compactionNoProgress": "Compaction made no progress",
  "store.notifyPermission": "Permission requested: {tool}",
  "store.notifyAgentPermission": "{agent} requests permission: {tool}",
  "store.notifyQuestion": "Agent has a question",
  "store.outcome.completed": "Turn completed",
  "store.outcome.failed": "Turn failed",
  "store.outcome.interrupted": "Turn interrupted",
  "store.outcome.aborted": "Turn aborted",
  "store.outcome.generic": "Turn finished ({outcome})",
  "store.pushUnsupported": "Web Push is not supported in this browser",
  "store.pushServerDisabled": "Web Push is disabled on the server",
  "store.pushDenied": "Notification permission was not granted",
  "store.pushBlocked": "Notifications are blocked in browser settings",
  "store.pushMissingKeys": "Push subscription keys are missing",

  "time.justNow": "Just now",
  "time.minutesAgo": "{n}m ago",
  "time.hoursAgo": "{n}h ago",
} as const;

export type I18nKey = keyof typeof EN;

const ZH_CN: Record<I18nKey, string> = {
  "app.connecting": "正在连接 letcode…",
  "app.openSessions": "打开会话列表",
  "app.settings": "设置",
  "app.dismiss": "关闭",
  "app.status.connected": "已连接",
  "app.status.connecting": "连接中",
  "app.status.reconnecting": "正在重连…",
  "app.status.disconnected": "已断开",
  "app.tokensTooltip": "上下文用量 {used} / {window}",

  "login.subtitle": "远程工作区会话",
  "login.tokenLabel": "访问令牌",
  "login.tokenPlaceholder": "粘贴 letcode web 输出的令牌",
  "login.showToken": "显示令牌",
  "login.hideToken": "隐藏令牌",
  "login.signIn": "登录",
  "login.connecting": "连接中…",
  "login.pairHintBefore": "也可以直接打开 ",
  "login.pairHintAfter": " 打印的配对链接自动登录。",

  "sidebar.newSession": "新建会话",
  "sidebar.close": "关闭侧边栏",
  "sidebar.sessions": "历史会话",
  "sidebar.empty": "暂无历史会话",
  "sidebar.archived": "已归档",
  "sidebar.rename": "重命名会话",
  "sidebar.save": "保存",
  "sidebar.cancel": "取消",
  "sidebar.undo": "撤销",
  "sidebar.redo": "重做",
  "sidebar.compact": "压缩",
  "sidebar.untitled": "未命名会话",

  "messages.loadEarlier": "加载更早消息",
  "messages.loading": "加载中…",
  "messages.todos": "任务清单",
  "messages.emptyTitle": "工作区 {workspace}",
  "messages.emptySubtitle": "输入指令让 letcode 阅读代码、修改文件或执行命令。",
  "messages.hintEnter": "Enter 发送",
  "messages.hintNewline": "Shift + Enter 换行",
  "messages.hintPaste": "支持粘贴或上传图片",
  "messages.reasoning": "思考过程",
  "messages.reasoningStreaming": "思考中…",
  "messages.contextSummary": "上下文摘要",
  "messages.running": "处理中…",
  "messages.compacting": "正在压缩上下文…",
  "messages.scrollBottom": "回到底部",
  "messages.copy": "复制",
  "messages.copied": "已复制",

  "todo.pending": "待处理",
  "todo.in_progress": "进行中",
  "todo.blocked": "受阻",
  "todo.completed": "已完成",
  "todo.cancelled": "已取消",

  "tool.status.running": "运行中",
  "tool.status.success": "完成",
  "tool.status.failure": "失败",
  "tool.status.cancelled": "已取消",
  "tool.arguments": "参数",
  "tool.output": "输出",
  "tool.showFull": "显示完整输出 ({kb} KB)",
  "tool.empty": "无参数或输出记录。",

  "interaction.permission": "权限确认",
  "interaction.allowOnce": "允许一次",
  "interaction.allowAlways": "总是允许",
  "interaction.deny": "拒绝",
  "interaction.question": "需要回答",
  "interaction.subagent": "子代理",
  "interaction.customPlaceholder": "或输入自定义回答…",
  "interaction.submit": "提交",
  "interaction.cancel": "取消",
  "interaction.queued": "排队中",
  "interaction.cancelQueued": "取消排队消息",

  "composer.placeholder": "向 letcode 发送消息…",
  "composer.placeholderRunning": "输入消息以加入待发送队列…",
  "composer.attach": "添加图片",
  "composer.removeAttachment": "移除图片",
  "composer.stop": "停止",
  "composer.send": "发送",
  "composer.uploadFailed": "图片上传失败",

  "settings.title": "设置",
  "settings.close": "关闭",
  "settings.language": "语言",
  "settings.theme": "外观",
  "settings.theme.dark": "深色",
  "settings.theme.light": "浅色",
  "settings.theme.system": "跟随系统",
  "settings.model": "模型",
  "settings.reasoning": "推理强度",
  "settings.permissionMode": "权限模式",
  "settings.permission.safe": "安全",
  "settings.permission.default": "默认",
  "settings.permission.auto": "自动",
  "settings.permission.yolo": "全放行",
  "settings.fastMode": "极速模式",
  "settings.fast.off": "关闭",
  "settings.fast.fast": "快速",
  "settings.fast.ultrafast": "极速",
  "settings.pushTitle": "浏览器推送通知",
  "settings.pushHint": "权限确认、提问或回合完成时发送通知",
  "settings.pushDisabled": "服务端未启用推送",
  "settings.pushEnabled": "已开启",
  "settings.pushEnable": "开启",
  "settings.signOut": "退出登录",

  "store.unexpectedError": "发生未知错误",
  "store.pairFailed": "配对失败，请手动输入访问令牌。",
  "store.connectFailed": "无法连接到服务器",
  "store.authFailed": "身份验证失败",
  "store.retryBanner": "正在重试 {attempt}/{max}（{delay} 秒后）",
  "store.compactionNoProgress": "上下文压缩未产生进展",
  "store.notifyPermission": "请求权限 {tool}",
  "store.notifyAgentPermission": "{agent} 请求权限 {tool}",
  "store.notifyQuestion": "代理提出了一个问题",
  "store.outcome.completed": "回合已完成",
  "store.outcome.failed": "回合执行失败",
  "store.outcome.interrupted": "回合已中断",
  "store.outcome.aborted": "回合已中止",
  "store.outcome.generic": "回合结束 ({outcome})",
  "store.pushUnsupported": "当前浏览器不支持 Web Push",
  "store.pushServerDisabled": "服务端未启用 Web Push",
  "store.pushDenied": "未授予浏览器通知权限",
  "store.pushBlocked": "浏览器设置中已阻止通知权限",
  "store.pushMissingKeys": "缺少推送订阅密钥",

  "time.justNow": "刚刚",
  "time.minutesAgo": "{n} 分钟前",
  "time.hoursAgo": "{n} 小时前",
};

const DICTIONARIES: Record<Locale, Record<I18nKey, string>> = {
  en: EN,
  "zh-CN": ZH_CN,
};

export function t(
  key: I18nKey,
  params?: Record<string, string | number>,
): string {
  const dict = DICTIONARIES[locale()];
  let text = dict[key] ?? EN[key];
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      text = text.replaceAll(`{${k}}`, String(v));
    }
  }
  return text;
}

export function formatRelativeTime(ms?: number | null): string {
  if (!ms) {
    return "";
  }
  const diffSec = Math.floor((Date.now() - ms) / 1000);
  if (diffSec < 45) {
    return t("time.justNow");
  }
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) {
    return t("time.minutesAgo", { n: diffMin });
  }
  const diffHour = Math.floor(diffMin / 60);
  if (diffHour < 24) {
    return t("time.hoursAgo", { n: diffHour });
  }
  try {
    return new Date(ms).toLocaleDateString(locale(), {
      month: "short",
      day: "numeric",
    });
  } catch {
    return "";
  }
}
