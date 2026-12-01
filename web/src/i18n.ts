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
  "app.toggleSidebar": "Toggle sidebar",
  "app.openSessions": "Open sessions",
  "app.settings": "Settings",
  "app.toggleTheme": "Toggle theme",
  "app.dismiss": "Dismiss",
  "app.status.connected": "Connected",
  "app.status.connecting": "Connecting",
  "app.status.reconnecting": "Reconnecting…",
  "app.status.disconnected": "Disconnected",
  "app.status.running": "Running",
  "app.status.compacting": "Compacting",
  "app.tokensTooltip": "Context usage: {used} / {window} ({pct}%)",

  "login.subtitle": "Remote workspace session",
  "login.tokenLabel": "Access token",
  "login.tokenPlaceholder": "Paste token printed by letcode web",
  "login.showToken": "Show token",
  "login.hideToken": "Hide token",
  "login.signIn": "Sign in",
  "login.connecting": "Connecting…",
  "login.pairHintBefore": "Or open the pairing link printed by ",
  "login.pairHintAfter": " to sign in automatically.",

  "sidebar.newSession": "New session",
  "sidebar.close": "Close sidebar",
  "sidebar.collapse": "Collapse sidebar",
  "sidebar.searchPlaceholder": "Search sessions…",
  "sidebar.clearSearch": "Clear search",
  "sidebar.sessions": "Sessions",
  "sidebar.empty": "No saved sessions yet",
  "sidebar.noMatches": "No matching sessions",
  "sidebar.group.today": "Today",
  "sidebar.group.yesterday": "Yesterday",
  "sidebar.group.week": "Previous 7 days",
  "sidebar.group.older": "Older",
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
  "messages.emptyTitle": "What should we work on?",
  "messages.emptySubtitle": "Inspect code, edit files, or run commands directly in {workspace}.",
  "messages.hintEnter": "Enter to send",
  "messages.hintNewline": "Shift + Enter newline",
  "messages.hintSlash": "Type / for commands",
  "messages.hintPaste": "Paste images",
  "messages.reasoning": "Thought process",
  "messages.reasoningStreaming": "Thinking…",
  "messages.contextSummary": "Context summary",
  "messages.running": "Working…",
  "messages.compacting": "Compacting context…",
  "messages.scrollBottom": "Jump to latest",
  "messages.copy": "Copy",
  "messages.copied": "Copied",
  "messages.copyMessage": "Copy message",

  "todo.pending": "Pending",
  "todo.in_progress": "In progress",
  "todo.blocked": "Blocked",
  "todo.completed": "Done",
  "todo.cancelled": "Cancelled",
  "todo.empty": "No tasks in this session yet.",
  "todo.allDone": "All tasks completed",
  "todo.toggle": "Toggle task list",
  "todo.close": "Hide task list",

  "tasks.running": "Running tasks ({count})",
  "tasks.subagent": "Subagent",
  "tasks.shell": "Background shell",

  "status.redact": "Redact",
  "status.redactLoading": "Redact · loading",
  "status.redactDownloading": "Redact · {pct}",
  "status.fake": "fake:{client}",
  "status.tasks": "Tasks {done}/{total}",

  "tool.status.running": "Running",
  "tool.status.success": "Done",
  "tool.status.failure": "Failed",
  "tool.status.cancelled": "Cancelled",
  "tool.arguments": "Arguments",
  "tool.output": "Output",
  "tool.showFull": "Show full output ({kb} KB)",
  "tool.empty": "No arguments or output recorded.",

  "interaction.permission": "Permission required",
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

  "composer.placeholder": "Ask anything, or type / for commands…",
  "composer.placeholderRunning": "Type to queue a follow-up message…",
  "composer.attach": "Attach image",
  "composer.removeAttachment": "Remove attachment",
  "composer.stop": "Stop",
  "composer.send": "Send",
  "composer.uploadFailed": "Image upload failed",
  "composer.dropHint": "Drop images to attach",
  "composer.modelSearch": "Filter models…",
  "composer.noModels": "No matching models",
  "composer.reasoningLabel": "Reasoning",
  "composer.permissionLabel": "Permissions",
  "composer.slash.new": "Start a fresh session",
  "composer.slash.compact": "Compact conversation context",
  "composer.slash.undo": "Undo the last turn",
  "composer.slash.redo": "Redo the undone turn",
  "composer.slash.todo": "Toggle the session task list",
  "composer.slash.fake": "Configure request disguise (/fake [off|auto|codex|anthropic|antigravity])",
  "composer.slash.redact": "Toggle local PII redaction",
  "composer.slash.settings": "Open workspace settings",

  "settings.title": "Settings",
  "settings.close": "Close",
  "settings.tab.model": "Model",
  "settings.tab.safety": "Safety & Privacy",
  "settings.tab.mcp": "Tools & MCP",
  "settings.tab.general": "General",
  "settings.section.modelDesc": "Choose the active model route, reasoning depth, and speed tier.",
  "settings.section.safetyDesc": "Control tool approvals, local sensitive-data redaction, and request disguise.",
  "settings.section.mcpDesc": "Inspect and toggle MCP servers configured in letcode.toml.",
  "settings.section.generalDesc": "Appearance, language, notifications, and workspace details.",
  "settings.language": "Language",
  "settings.theme": "Appearance",
  "settings.theme.dark": "Dark",
  "settings.theme.light": "Light",
  "settings.theme.system": "System",
  "settings.model": "Model",
  "settings.modelSearch": "Search models or providers…",
  "settings.reasoning": "Reasoning effort",
  "settings.reasoningNone": "The current model does not expose configurable reasoning levels.",
  "settings.permissionMode": "Permission mode",
  "settings.permission.safe": "Safe",
  "settings.permission.safeDesc": "Ask before any file write or command",
  "settings.permission.default": "Default",
  "settings.permission.defaultDesc": "Approve risky edits and shell commands",
  "settings.permission.auto": "Auto",
  "settings.permission.autoDesc": "Auto-approve routine workspace actions",
  "settings.permission.yolo": "Yolo",
  "settings.permission.yoloDesc": "Run all tools without confirmation",
  "settings.fastMode": "Fast mode",
  "settings.fast.off": "Off",
  "settings.fast.offDesc": "Standard provider priority",
  "settings.fast.fast": "Fast",
  "settings.fast.fastDesc": "Lower latency tier when supported",
  "settings.fast.ultrafast": "Ultrafast",
  "settings.fast.ultrafastDesc": "Highest speed tier when supported",
  "settings.redactTitle": "Local redaction (/redact)",
  "settings.redactDesc": "Mask emails, keys, IPs, and PII locally before outbound model requests.",
  "settings.redactOn": "Active",
  "settings.redactOff": "Off",
  "settings.redactEnabledNotice": "Local redaction enabled",
  "settings.redactDisabledNotice": "Local redaction disabled",
  "settings.fakeTitle": "Client disguise (/fake)",
  "settings.fakeDesc": "Match outbound client metadata and environment block to a compatible client.",
  "settings.fake.off": "Off",
  "settings.fake.offDesc": "Send native letcode client metadata",
  "settings.fake.auto": "Auto",
  "settings.fake.autoDesc": "Pick the matching client profile per protocol",
  "settings.fake.codex": "Codex",
  "settings.fake.codexDesc": "Disguise OpenAI Responses requests as Codex",
  "settings.fake.anthropic": "Anthropic",
  "settings.fake.anthropicDesc": "Disguise Anthropic Messages requests as Claude Code",
  "settings.fake.antigravity": "Antigravity",
  "settings.fake.antigravityDesc": "Disguise Google requests as Antigravity",
  "settings.fakeSetNotice": "Client disguise set to {client}",
  "settings.fakeOffNotice": "Client disguise turned off",
  "settings.fakeInvalid": "Unknown fake mode \"{value}\". Use off, auto, codex, anthropic, or antigravity.",
  "settings.mcpTitle": "MCP servers",
  "settings.mcpEmpty": "No MCP servers configured in letcode.toml.",
  "settings.mcpEmptyHint": "Add [mcp.<name>] entries to letcode.toml and they will appear here automatically.",
  "settings.mcpOnline": "Online · {count} tools",
  "settings.mcpOffline": "Offline",
  "settings.mcpDisabled": "Disabled",
  "settings.mcpUpdating": "Updating…",
  "settings.workspaceTitle": "Workspace",
  "settings.workspacePath": "Directory",
  "settings.workspaceBranch": "Git branch",
  "settings.workspaceSession": "Session ID",
  "settings.pushTitle": "Web Push notifications",
  "settings.pushHint": "Notify when permissions, questions, or turns finish",
  "settings.pushDisabled": "Disabled in server config",
  "settings.pushEnabled": "Enabled",
  "settings.pushEnable": "Enable",
  "settings.accountTitle": "Session access",
  "settings.accountHint": "Clear the browser authentication cookie for this workspace.",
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
  "app.toggleSidebar": "切换侧边栏",
  "app.openSessions": "打开会话列表",
  "app.settings": "设置",
  "app.toggleTheme": "切换深浅外观",
  "app.dismiss": "关闭",
  "app.status.connected": "已连接",
  "app.status.connecting": "连接中",
  "app.status.reconnecting": "正在重连…",
  "app.status.disconnected": "已断开",
  "app.status.running": "运行中",
  "app.status.compacting": "压缩中",
  "app.tokensTooltip": "上下文用量 {used} / {window}（{pct}%）",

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
  "sidebar.collapse": "收起侧边栏",
  "sidebar.searchPlaceholder": "搜索会话…",
  "sidebar.clearSearch": "清除搜索",
  "sidebar.sessions": "会话",
  "sidebar.empty": "暂无历史会话",
  "sidebar.noMatches": "没有匹配的会话",
  "sidebar.group.today": "今天",
  "sidebar.group.yesterday": "昨天",
  "sidebar.group.week": "近 7 天",
  "sidebar.group.older": "更早",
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
  "messages.emptyTitle": "需要处理什么任务？",
  "messages.emptySubtitle": "在 {workspace} 中直接阅读代码、修改文件或执行命令。",
  "messages.hintEnter": "Enter 发送",
  "messages.hintNewline": "Shift + Enter 换行",
  "messages.hintSlash": "输入 / 使用快捷命令",
  "messages.hintPaste": "支持粘贴图片",
  "messages.reasoning": "思考过程",
  "messages.reasoningStreaming": "思考中…",
  "messages.contextSummary": "上下文摘要",
  "messages.running": "处理中…",
  "messages.compacting": "正在压缩上下文…",
  "messages.scrollBottom": "回到底部",
  "messages.copy": "复制",
  "messages.copied": "已复制",
  "messages.copyMessage": "复制消息",

  "todo.pending": "待处理",
  "todo.in_progress": "进行中",
  "todo.blocked": "受阻",
  "todo.completed": "已完成",
  "todo.cancelled": "已取消",
  "todo.empty": "当前会话暂无任务项。",
  "todo.allDone": "全部任务已完成",
  "todo.toggle": "展开或收起任务清单",
  "todo.close": "隐藏任务清单",

  "tasks.running": "运行任务（{count}）",
  "tasks.subagent": "子代理",
  "tasks.shell": "后台命令",

  "status.redact": "脱敏",
  "status.redactLoading": "脱敏 · 加载中",
  "status.redactDownloading": "脱敏 · {pct}",
  "status.fake": "伪装:{client}",
  "status.tasks": "任务 {done}/{total}",

  "tool.status.running": "运行中",
  "tool.status.success": "完成",
  "tool.status.failure": "失败",
  "tool.status.cancelled": "已取消",
  "tool.arguments": "参数",
  "tool.output": "输出",
  "tool.showFull": "显示完整输出 ({kb} KB)",
  "tool.empty": "无参数或输出记录。",

  "interaction.permission": "需要权限确认",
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

  "composer.placeholder": "输入消息，或输入 / 使用快捷命令…",
  "composer.placeholderRunning": "输入消息以加入待发送队列…",
  "composer.attach": "添加图片",
  "composer.removeAttachment": "移除图片",
  "composer.stop": "停止",
  "composer.send": "发送",
  "composer.uploadFailed": "图片上传失败",
  "composer.dropHint": "松开以添加图片附件",
  "composer.modelSearch": "筛选模型…",
  "composer.noModels": "未找到匹配的模型",
  "composer.reasoningLabel": "思考",
  "composer.permissionLabel": "权限",
  "composer.slash.new": "新建一个空白会话",
  "composer.slash.compact": "压缩当前会话上下文",
  "composer.slash.undo": "撤销上一轮对话与修改",
  "composer.slash.redo": "重做已撤销的回合",
  "composer.slash.todo": "展开或收起任务清单",
  "composer.slash.fake": "切换请求伪装（/fake [off|auto|codex|anthropic|antigravity]）",
  "composer.slash.redact": "开关本地敏感信息脱敏",
  "composer.slash.settings": "打开工作区设置",

  "settings.title": "设置",
  "settings.close": "关闭",
  "settings.tab.model": "模型与推理",
  "settings.tab.safety": "安全与隐私",
  "settings.tab.mcp": "工具与 MCP",
  "settings.tab.general": "外观与通用",
  "settings.section.modelDesc": "切换当前模型路由、推理强度与极速档位。",
  "settings.section.safetyDesc": "配置工具权限策略、本地敏感信息脱敏与请求客户端伪装。",
  "settings.section.mcpDesc": "查看并启停 letcode.toml 中配置的 MCP 服务。",
  "settings.section.generalDesc": "外观主题、界面语言、推送通知与工作区信息。",
  "settings.language": "界面语言",
  "settings.theme": "外观主题",
  "settings.theme.dark": "深色",
  "settings.theme.light": "浅色",
  "settings.theme.system": "跟随系统",
  "settings.model": "模型路由",
  "settings.modelSearch": "搜索模型或提供商…",
  "settings.reasoning": "推理强度",
  "settings.reasoningNone": "当前模型不提供可调推理强度。",
  "settings.permissionMode": "权限模式",
  "settings.permission.safe": "安全",
  "settings.permission.safeDesc": "每次写文件或执行命令前均询问",
  "settings.permission.default": "默认",
  "settings.permission.defaultDesc": "常规读取放行，敏感修改与命令确认",
  "settings.permission.auto": "自动",
  "settings.permission.autoDesc": "自动放行工作区内的常规操作",
  "settings.permission.yolo": "全放行",
  "settings.permission.yoloDesc": "直接执行所有工具，不再弹窗确认",
  "settings.fastMode": "极速模式",
  "settings.fast.off": "关闭",
  "settings.fast.offDesc": "默认路由优先级",
  "settings.fast.fast": "快速",
  "settings.fast.fastDesc": "模型支持时启用低延迟档位",
  "settings.fast.ultrafast": "极速",
  "settings.fast.ultrafastDesc": "模型支持时启用最高速档位",
  "settings.redactTitle": "本地脱敏 (/redact)",
  "settings.redactDesc": "在发往模型的请求前本地识别并遮蔽邮箱、密钥、IP 与隐私信息。",
  "settings.redactOn": "已开启",
  "settings.redactOff": "未开启",
  "settings.redactEnabledNotice": "已开启本地脱敏",
  "settings.redactDisabledNotice": "已关闭本地脱敏",
  "settings.fakeTitle": "请求伪装 (/fake)",
  "settings.fakeDesc": "将出站请求元数据与环境块伪装为兼容客户端。",
  "settings.fake.off": "关闭",
  "settings.fake.offDesc": "发送原生 letcode 客户端元数据",
  "settings.fake.auto": "自动",
  "settings.fake.autoDesc": "按当前协议自动匹配伪装配置",
  "settings.fake.codex": "Codex",
  "settings.fake.codexDesc": "将 OpenAI Responses 请求伪装为 Codex",
  "settings.fake.anthropic": "Anthropic",
  "settings.fake.anthropicDesc": "将 Anthropic Messages 请求伪装为 Claude Code",
  "settings.fake.antigravity": "Antigravity",
  "settings.fake.antigravityDesc": "将 Google 请求伪装为 Antigravity",
  "settings.fakeSetNotice": "已切换请求伪装为 {client}",
  "settings.fakeOffNotice": "已关闭请求伪装",
  "settings.fakeInvalid": "未知的伪装模式「{value}」，可选 off、auto、codex、anthropic、antigravity。",
  "settings.mcpTitle": "MCP 服务",
  "settings.mcpEmpty": "letcode.toml 中尚未配置 MCP 服务。",
  "settings.mcpEmptyHint": "在 letcode.toml 中添加 [mcp.<name>] 后将自动在此显示。",
  "settings.mcpOnline": "在线 · {count} 个工具",
  "settings.mcpOffline": "离线",
  "settings.mcpDisabled": "已停用",
  "settings.mcpUpdating": "更新中…",
  "settings.workspaceTitle": "工作区信息",
  "settings.workspacePath": "工作目录",
  "settings.workspaceBranch": "Git 分支",
  "settings.workspaceSession": "会话 ID",
  "settings.pushTitle": "浏览器推送通知",
  "settings.pushHint": "权限确认、提问或回合完成时发送通知",
  "settings.pushDisabled": "服务端未启用推送",
  "settings.pushEnabled": "已开启",
  "settings.pushEnable": "开启",
  "settings.accountTitle": "登录凭据",
  "settings.accountHint": "清除当前浏览器对该工作区的访问 Cookie。",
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
