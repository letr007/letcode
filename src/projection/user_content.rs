use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize};

mod attachment_media;

pub use attachment_media::{AttachmentMedia, AttachmentRejection, MAX_BINARY_ATTACHMENT_BYTES};

const IMAGE_PATCH_SIZE_PIXELS: u64 = 32;
/// A bounded charge for attachments whose dimensions cannot be inspected. This
/// avoids treating an opaque provider auto-detail image as free without
/// coupling the request builder to a model-specific image-pricing catalog.
const UNKNOWN_IMAGE_VISUAL_TOKENS: u64 = 4_096;

pub fn is_plain_text_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/javascript"
                | "application/typescript"
                | "application/x-yaml"
                | "application/yaml"
                | "application/toml"
        )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserAttachment {
    pub id: String,
    pub label: String,
    pub mime: String,
    pub data_url: String,
}

impl UserAttachment {
    pub fn from_bytes(label: impl Into<String>, mime: impl Into<String>, bytes: &[u8]) -> Self {
        let label = label.into();
        let mime = mime.into();
        let data_url = format!("data:{mime};base64,{}", STANDARD.encode(bytes));
        let prefix = if mime.starts_with("image/") {
            "image"
        } else {
            "media"
        };
        Self {
            id: format!("{prefix}-{}", stable_hash64(&data_url)),
            label,
            mime,
            data_url,
        }
    }

    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    pub fn is_pdf(&self) -> bool {
        self.mime == "application/pdf"
    }

    pub fn is_plain_text(&self) -> bool {
        is_plain_text_mime(&self.mime)
    }

    pub fn inline_text_block(&self) -> Result<String, String> {
        let prefix = format!("data:{};base64,", self.mime);
        let encoded = self
            .data_url
            .strip_prefix(&prefix)
            .ok_or_else(|| format!("invalid text attachment data URL for {}", self.id))?;
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|error| format!("invalid text attachment data: {error}"))?;
        let text = String::from_utf8(bytes)
            .map_err(|error| format!("invalid UTF-8 in text attachment {}: {error}", self.id))?;
        Ok(format!("<file name=\"{}\">\n{text}\n</file>", self.label))
    }

    pub fn placeholder_summary(&self) -> String {
        if self.is_image() {
            format!("[Image: {}]", self.label)
        } else {
            format!("[File: {} ({})]", self.label, self.mime)
        }
    }

    pub fn omitted_summary(&self, reason: &str) -> String {
        format!("{} (omitted: {reason})", self.placeholder_summary())
    }

    pub fn prompt_plan_placeholder(&self) -> String {
        let kind = if self.is_image() {
            "ImageAttachment"
        } else {
            "MediaAttachment"
        };
        format!(
            "[{kind} id={} label={} mime={} content_hash={}]",
            self.id,
            self.label,
            self.mime,
            stable_hash64(&self.data_url)
        )
    }

    /// Estimates provider visual input from PNG dimensions, not data-URL
    /// transport size. Clipboard images are PNG data URLs, so decoding only
    /// the fixed PNG signature and IHDR prefix avoids expanding their payload.
    pub fn visual_token_charge(&self) -> u64 {
        if self.is_plain_text() {
            let prefix_len = "data:;base64,".len() + self.mime.len();
            let b64_len = self.data_url.len().saturating_sub(prefix_len) as u64;
            let approx_bytes = (b64_len * 3) / 4;
            return approx_bytes.div_ceil(4).max(1);
        }
        if !self.is_image() {
            return (self.data_url.len() as u64 / 128).clamp(512, 16_384);
        }
        png_dimensions(&self.data_url)
            .map(|(width, height)| {
                width
                    .div_ceil(IMAGE_PATCH_SIZE_PIXELS)
                    .saturating_mul(height.div_ceil(IMAGE_PATCH_SIZE_PIXELS))
            })
            .filter(|tokens| *tokens > 0)
            .unwrap_or(UNKNOWN_IMAGE_VISUAL_TOKENS)
    }
}

fn png_dimensions(data_url: &str) -> Option<(u64, u64)> {
    const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    // PNG signature, IHDR chunk length/type, and the width and height.
    const PNG_HEADER_BYTES: usize = 24;
    const PNG_HEADER_BASE64_BYTES: usize = 32;

    let encoded = data_url.strip_prefix("data:image/png;base64,")?;
    let header = STANDARD
        .decode(encoded.get(..PNG_HEADER_BASE64_BYTES)?)
        .ok()?;
    if header.len() != PNG_HEADER_BYTES
        || header[..8] != PNG_SIGNATURE
        || header[12..16] != *b"IHDR"
    {
        return None;
    }

    let width = u32::from_be_bytes(header[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(header[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((u64::from(width), u64::from(height)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UserMessagePart {
    Text {
        text: String,
    },
    Command {
        invocation: String,
        prompt: String,
    },
    #[serde(rename = "attachment", alias = "image")]
    Attachment {
        attachment: UserAttachment,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSkillMaterial {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct UserMessageContent {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) agent_message: bool,
    #[serde(skip_serializing)]
    pub text: String,
    #[serde(skip_serializing)]
    pub attachments: Vec<UserAttachment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<UserMessagePart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_material: Vec<UserSkillMaterial>,
}

impl<'de> Deserialize<'de> for UserMessageContent {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct StructuredUserMessageContent {
            #[serde(default)]
            agent_message: bool,
            #[serde(default)]
            text: String,
            #[serde(default)]
            attachments: Vec<UserAttachment>,
            #[serde(default)]
            parts: Vec<UserMessagePart>,
            #[serde(default)]
            selected_skills: Vec<String>,
            #[serde(default)]
            skill_material: Option<Vec<UserSkillMaterial>>,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Text(String),
            Structured(StructuredUserMessageContent),
        }

        match Repr::deserialize(deserializer)? {
            Repr::Text(text) => Ok(UserMessageContent::new(text, Vec::new())),
            Repr::Structured(content) => {
                let mut message = if content.parts.is_empty() {
                    UserMessageContent::new(content.text, content.attachments)
                } else {
                    UserMessageContent::from_parts(content.parts)
                };
                message.agent_message = content.agent_message;
                message.selected_skills = content.selected_skills;
                message.skill_material = content.skill_material.unwrap_or_else(|| {
                    message
                        .selected_skills
                        .iter()
                        .map(|name| UserSkillMaterial {
                            name: name.clone(),
                            content: None,
                        })
                        .collect()
                });
                Ok(message)
            }
        }
    }
}

impl UserMessageContent {
    pub(crate) fn from_agent(text: String) -> Self {
        Self {
            agent_message: true,
            ..Self::from(text)
        }
    }

    pub fn new(text: impl Into<String>, attachments: Vec<UserAttachment>) -> Self {
        let text = text.into();
        let mut parts = Vec::with_capacity(1 + attachments.len());
        if !text.is_empty() {
            parts.push(UserMessagePart::Text { text: text.clone() });
        }
        parts.extend(
            attachments
                .iter()
                .cloned()
                .map(|attachment| UserMessagePart::Attachment { attachment }),
        );
        Self {
            agent_message: false,
            text,
            attachments,
            parts,
            selected_skills: Vec::new(),
            skill_material: Vec::new(),
        }
    }

    pub fn from_parts(parts: Vec<UserMessagePart>) -> Self {
        let text = parts
            .iter()
            .filter_map(|part| match part {
                UserMessagePart::Text { text } => Some(text.as_str()),
                UserMessagePart::Command { invocation, .. } => Some(invocation.as_str()),
                UserMessagePart::Attachment { .. } => None,
            })
            .collect::<String>();
        let attachments = parts
            .iter()
            .filter_map(|part| match part {
                UserMessagePart::Text { .. } | UserMessagePart::Command { .. } => None,
                UserMessagePart::Attachment { attachment } => Some(attachment.clone()),
            })
            .collect();
        Self {
            agent_message: false,
            text,
            attachments,
            parts,
            selected_skills: Vec::new(),
            skill_material: Vec::new(),
        }
    }

    pub fn with_selected_skills(mut self, selected_skills: Vec<String>) -> Self {
        self.selected_skills = selected_skills;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.selected_skills.is_empty()
            && self.parts().iter().all(
                |part| matches!(part, UserMessagePart::Text { text } if text.trim().is_empty()),
            )
    }

    pub fn has_no_parts(&self) -> bool {
        self.selected_skills.is_empty() && self.parts().is_empty()
    }

    pub fn trim_outer_text(&mut self) {
        let mut parts = self.parts();
        if let Some(UserMessagePart::Text { text }) = parts.first_mut() {
            *text = text.trim_start().to_string();
        }
        if let Some(UserMessagePart::Text { text }) = parts.last_mut() {
            *text = text.trim_end().to_string();
        }
        parts.retain(|part| !matches!(part, UserMessagePart::Text { text } if text.is_empty()));
        self.replace_parts(parts);
    }

    pub fn replace_parts(&mut self, parts: Vec<UserMessagePart>) {
        let updated = Self::from_parts(parts);
        self.text = updated.text;
        self.attachments = updated.attachments;
        self.parts = updated.parts;
    }

    pub(crate) fn skill_blocks(&self) -> impl Iterator<Item = String> + '_ {
        self.skill_material.iter().map(|skill| {
            skill
                .content
                .clone()
                .unwrap_or_else(|| format!("[Skill: {}]", skill.name))
        })
    }

    pub fn parts(&self) -> Vec<UserMessagePart> {
        if !self.parts.is_empty() {
            return self.parts.clone();
        }

        let mut parts = Vec::with_capacity(1 + self.attachments.len());
        if !self.text.is_empty() {
            parts.push(UserMessagePart::Text {
                text: self.text.clone(),
            });
        }
        parts.extend(
            self.attachments
                .iter()
                .cloned()
                .map(|attachment| UserMessagePart::Attachment { attachment }),
        );
        parts
    }

    pub fn display_text(&self) -> String {
        self.selected_skills
            .iter()
            .map(|name| format!("[Skill: {name}]"))
            .chain(self.parts().into_iter().map(|part| match part {
                UserMessagePart::Text { text } => text,
                UserMessagePart::Command { invocation, .. } => invocation,
                UserMessagePart::Attachment { attachment } => attachment.placeholder_summary(),
            }))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn prompt_plan_text(&self) -> String {
        self.skill_blocks()
            .chain(self.parts().into_iter().map(|part| match part {
                UserMessagePart::Text { text } => text,
                UserMessagePart::Command { prompt, .. } => prompt,
                UserMessagePart::Attachment { attachment } => attachment.prompt_plan_placeholder(),
            }))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn stable_hash64(input: &str) -> String {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x00000100000001b3;

    let mut hash = OFFSET_BASIS;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }

    format!("{:016x}", hash)
}

impl From<&str> for UserMessageContent {
    fn from(value: &str) -> Self {
        Self::new(value, Vec::new())
    }
}

impl From<String> for UserMessageContent {
    fn from(value: String) -> Self {
        Self::new(value, Vec::new())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserMessageSubmission {
    pub id: String,
    pub content: UserMessageContent,
}

impl UserMessageSubmission {
    pub fn new(id: impl Into<String>, content: UserMessageContent) -> Self {
        Self {
            id: id.into(),
            content,
        }
    }

    pub fn text(&self) -> &str {
        &self.content.text
    }
}

impl PartialEq for UserMessageSubmission {
    fn eq(&self, other: &Self) -> bool {
        self.content == other.content
    }
}

impl Eq for UserMessageSubmission {}

impl PartialEq<String> for UserMessageSubmission {
    fn eq(&self, other: &String) -> bool {
        self.text() == other
    }
}

impl PartialEq<&str> for UserMessageSubmission {
    fn eq(&self, other: &&str) -> bool {
        self.text() == *other
    }
}

impl From<&str> for UserMessageSubmission {
    fn from(value: &str) -> Self {
        Self::new(
            format!("test-submission-{value}"),
            UserMessageContent::from(value),
        )
    }
}

impl From<String> for UserMessageSubmission {
    fn from(value: String) -> Self {
        let id = format!("test-submission-{value}");
        Self::new(id, UserMessageContent::from(value))
    }
}

#[cfg(test)]
#[path = "../../tests/internal/projection/user_content/user_content_tests.rs"]
mod tests;
