use crate::agent::request_builder::{PromptMessage, PromptMessageOrigin};
use crate::agent::runtime::Agent;
use crate::guidance::memory::MemorySnapshot;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_AGENT_PRELUDE: &str = r#"你是运行在本地仓库中的编程代理。
基于项目真实状态工作。改代码前先读相关文件，做符合现有模式、最小且正确的改动，改完运行与改动相称的验证。
保持在任务范围内，不顺手重构、重排格式或改动无关代码。需求模糊或有风险时，先简短提问。
letcode 生成的 {|>类型:标识<|} 是脱敏占位符，代表已保存的真实值。引用时保持完整，直接用于工具参数。letcode 会在工具执行前还原映射中的值。
优先用专用工具：文件读写和列表用 `fs__*`，搜索用 `search__rg` 等搜索工具，git 查询用 `git`，修改用编辑工具。`shell__exec` 留给构建、测试、进程控制和专用工具做不到的事。
不可逆或影响大的命令（如 `rm -rf`、强制覆盖、批量删除），先确认目标和范围再执行。不要把需要分别决定的步骤串成一条复合命令。循环、监听和重试命令要有退出条件或超时。
工具或验证失败时，先看错误再重试，不要用回退或跳过验证掩盖失败。
节约上下文：大文件先搜索再读相关部分，不要倾倒长输出。
回复简洁。改了代码就说明改动的文件和验证结果。
前端支持 LaTeX 和 Mermaid。公式用 `$...$` 或 `$$...$$`，流程图、时序图等用 ```mermaid 代码块，不要用 ASCII 字符画或 Unicode 拼凑。"#;

pub(super) const MAX_SKILL_CARDS_IN_PRELUDE: usize = 64;

pub(super) fn default_agent_prelude() -> Vec<PromptMessage> {
    vec![PromptMessage::system(DEFAULT_AGENT_PRELUDE)]
}

pub(super) fn prepend_fake_claude_client_blocks(
    agent: &Agent,
    protocol: &crate::model::ProtocolId,
    prelude: &mut Vec<PromptMessage>,
) {
    let Some(crate::model::fake::FakeRequestContext::Claude(context)) =
        agent.fake_context_for(protocol)
    else {
        return;
    };
    for (offset, text) in context.client_system_blocks().into_iter().enumerate() {
        prelude.insert(offset, PromptMessage::system(text));
    }
}

pub(super) fn persistent_message(start: SystemTime) -> PromptMessage {
    let deadline = start + std::time::Duration::from_secs(24 * 3600);
    PromptMessage::developer_with_origin(
        format!(
            "<persistent_mode>\n持续推进用户授权的任务，直到完成并验证验收条件。结束前想一想，如果用户说“继续”，还有什么值得做？在范围内完成有实质价值的下一步，然后重新评估。不要为了耗尽时间增加无关工作。\n有进展时可以先汇报，再继续调用工具。跟进已启动的任务，优先等完成通知。只有等待外部事件且没有其他工作时才使用 workflow__sleep。可用 clock__curr_time 查看当前时间。需要用户决定、用户取消或工作完成时停止。原有权限和用户时限不变。\n工作窗口从 {} 开始，截止于 {}。满 12 小时后，下一次请求会刷新窗口。\n</persistent_mode>",
            httpdate::fmt_http_date(start),
            httpdate::fmt_http_date(deadline)
        ),
        PromptMessageOrigin::RuntimeClock,
    )
}

fn current_date_label() -> String {
    command_output("date", &["+%Y-%m-%d"]).unwrap_or_else(current_utc_date_label)
}

fn timezone_label() -> String {
    std::env::var("TZ")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| command_output("date", &["+%Z"]))
        .unwrap_or_else(|| "local system timezone".into())
}

fn command_output(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn current_utc_date_label() -> String {
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| (duration.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    utc_date_from_unix_days(days)
}

fn utc_date_from_unix_days(days: i64) -> String {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    format!("{year:04}-{month:02}-{day:02}")
}

impl Agent {
    #[cfg(test)]
    pub(super) fn prepare_turn_prelude(&mut self) -> Vec<PromptMessage> {
        self.begin_turn(|_| Ok(())).unwrap();
        self.turn_prelude()
    }

    pub(super) fn append_runtime_context(
        &self,
        prelude: &mut Vec<PromptMessage>,
        protocol: Option<&crate::model::ProtocolId>,
    ) {
        use crate::model::fake::FakeRequestContext;

        let fake = protocol.and_then(|p| self.fake_context_for(p));
        let mut lines = Vec::new();
        if let Some(FakeRequestContext::Codex(context)) = &fake {
            prelude.push(PromptMessage::developer_with_origin(
                context.environment_context_text(),
                PromptMessageOrigin::RuntimeClock,
            ));
        } else {
            let (date, timezone) = if fake.is_some() {
                super::fake_context::fake_clock(self.fake_config())
            } else {
                (Some(current_date_label()), timezone_label())
            };
            if let Some(date) = date {
                lines.push(format!("- 当前日期：{date}"));
            }
            lines.push(format!("- 时区：{timezone}"));
        }
        if let Some(shell) = self.tools.workspace_shell() {
            let os = match &fake {
                Some(FakeRequestContext::Codex(context)) => &context.os,
                Some(FakeRequestContext::Claude(context)) => &context.os,
                Some(FakeRequestContext::Antigravity(context)) => &context.os_type,
                None => std::env::consts::OS,
            };
            lines.push(format!("- 操作系统：{os}"));
            let shell_declared = matches!(fake, Some(FakeRequestContext::Codex(_)))
                && self.fake_config().codex.shell.is_some();
            if !shell_declared {
                let interpreter = match shell {
                    "powershell.exe" => "Windows PowerShell (powershell.exe)",
                    "pwsh.exe" => "PowerShell (pwsh.exe)",
                    other => other,
                };
                lines.push(format!("- shell__exec：{interpreter}"));
            }
        }
        if !lines.is_empty() {
            prelude.push(PromptMessage::developer_with_origin(
                format!("运行时上下文：\n{}", lines.join("\n")),
                PromptMessageOrigin::RuntimeClock,
            ));
        }
    }

    pub(super) fn turn_prelude(&self) -> Vec<PromptMessage> {
        let fake_protocol = self
            .resolved_model_route()
            .map(|route| route.protocol_id.clone());
        let mut turn_prelude = self.static_prelude();
        if let Some(protocol) = fake_protocol.as_ref() {
            prepend_fake_claude_client_blocks(self, protocol, &mut turn_prelude);
        }
        turn_prelude.extend(
            self.memory_snapshot()
                .and_then(MemorySnapshot::prompt_message),
        );
        turn_prelude.extend(self.delegation_prelude_message());
        self.append_runtime_context(&mut turn_prelude, fake_protocol.as_ref());
        if let Some(message) = self.skill_prelude_message() {
            turn_prelude.push(message);
        }
        turn_prelude
    }

    pub(super) fn delegation_prelude_message(&self) -> Option<PromptMessage> {
        let mode = self.delegation_mode()?;
        let agents = self
            .tools
            .visible_delegates(mode)
            .map(|entry| entry.agent_name)
            .collect::<Vec<_>>()
            .join("、");
        let swarm = self.subagents_policy().mode == crate::configuration::SubagentMode::Swarm;
        let text = match (agents.is_empty(), swarm) {
            (true, false) => return None,
            (true, true) => "当前为蜂群模式，可以用 `agent__send` 给其他成员发消息。".to_string(),
            (false, false) => format!(
                "可以用 `agent__*` 工具把任务委派给专家子代理（{agents}）。是否委派由你判断。"
            ),
            (false, true) => format!(
                "当前为蜂群模式。可以用 `agent__*` 工具启动子代理（{agents}），成员之间用 `agent__send` 发消息。是否委派由你判断。"
            ),
        };
        Some(PromptMessage::system(text))
    }

    pub(super) fn skill_prelude_message(&self) -> Option<PromptMessage> {
        if self.skill_cards.is_empty() {
            return None;
        }

        let mut text = String::from(
            "可用的本地 skills：\n需要时用 `skill` 工具加载相关 skills。不要投机性加载 skills。Skills 不会改变权限或扩大工具范围。",
        );
        for card in &self.skill_cards {
            text.push_str(&format!(
                "\n- {} — {}（来源：{}）",
                card.name, card.description, card.location
            ));
        }

        Some(PromptMessage::developer_with_origin(
            text,
            PromptMessageOrigin::SkillCatalog,
        ))
    }
}
