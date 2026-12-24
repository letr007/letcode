import { ApiClientError } from "../api";
import { t, type I18nKey } from "../i18n";

function detailString(
  details: Record<string, unknown> | undefined,
  key: string,
): string | null {
  const value = details?.[key];
  return typeof value === "string" && value.trim() ? value : null;
}

const ANTHROPIC_DETAIL_KEYS: Record<string, I18nKey> = {
  "anthropic_thinking.mode must be disabled, adaptive, or budget":
    "settings.configError.anthropicThinkingMode",
  "anthropic_thinking.budget_tokens must be at least 1024":
    "settings.configError.anthropicBudgetMin",
  "anthropic_thinking.budget_tokens is only valid for budget thinking":
    "settings.configError.anthropicBudgetOnly",
  "anthropic_thinking.display must be summarized, omitted, or updates":
    "settings.configError.anthropicDisplayValue",
  "anthropic_thinking.display is not valid for disabled thinking":
    "settings.configError.anthropicDisplayDisabled",
  "anthropic_betas must be unique valid HTTP header values":
    "settings.configError.anthropicBetas",
  "anthropic_version must be a valid HTTP header value":
    "settings.configError.anthropicVersion",
};

function formatBindingError(
  field: string,
  failureCode: string | null,
  detail: string | null,
  reason: string | null,
): string {
  if (failureCode === "invalid_anthropic_thinking") {
    return t("settings.configError.anthropicThinkingDisabled", { field });
  }
  if (failureCode === "unsupported_anthropic_flavor") {
    return t("settings.configError.anthropicFlavor", { field });
  }
  if (failureCode === "invalid_anthropic_settings") {
    const mappedKey = detail ? ANTHROPIC_DETAIL_KEYS[detail] : undefined;
    if (mappedKey) {
      return t(mappedKey, { field });
    }
    return t("settings.configError.anthropicSettings", {
      field,
      detail: detail ?? reason ?? failureCode,
    });
  }
  return t("settings.configError.invalidBinding", {
    field,
    detail: detail ?? reason ?? failureCode ?? "",
  });
}

export function formatConfigError(err: unknown): string {
  if (!(err instanceof ApiClientError)) {
    return err instanceof Error ? err.message : t("store.unexpectedError");
  }

  const details = err.details;
  switch (err.code) {
    case "conflict": return t("settings.configError.conflict");
    case "config_missing_field": {
      const field = detailString(details, "field");
      if (field) return t("settings.configError.missingField", { field });
      break;
    }
    case "config_invalid_value": {
      const field = detailString(details, "field");
      const reason = detailString(details, "reason");
      if (field && reason) {
        return t("settings.configError.invalidValue", { field, reason });
      }
      break;
    }
    case "config_invalid_binding": {
      const field = detailString(details, "field") ?? "model";
      const failureCode = detailString(details, "failure_code");
      const detail = detailString(details, "detail");
      const reason = detailString(details, "reason");
      return formatBindingError(field, failureCode, detail, reason);
    }
    case "config_unknown_protocol": {
      const protocol = detailString(details, "protocol");
      if (protocol) return t("settings.configError.unknownProtocol", { protocol });
      break;
    }
    case "config_duplicate_header": {
      const header = detailString(details, "header");
      if (header) return t("settings.configError.duplicateHeader", { header });
      break;
    }
    case "config_reserved_header": {
      const header = detailString(details, "header");
      if (header) return t("settings.configError.reservedHeader", { header });
      break;
    }
  }

  return err.message || t("store.unexpectedError");
}
