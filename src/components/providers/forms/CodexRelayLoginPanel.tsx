import { useEffect, useMemo, useState } from "react";
import { ExternalLink, Loader2, LogIn, RefreshCw } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { relayApi, type RelaySyncResult } from "@/lib/api/relay";
import type { AppId } from "@/lib/api";
import { useProvidersQuery } from "@/lib/query/queries";
import { TEMPLATE_TYPES } from "@/config/constants";
import { APP_ICON_MAP } from "@/config/appConfig";
import type { CodexCatalogModel, Provider, ProviderMeta } from "@/types";
import type { OpenClawSuggestedDefaults } from "@/config/openclawProviderPresets";
import {
  extractCodexBaseUrl,
  extractCodexExperimentalBearerToken,
  extractCodexModelName,
} from "@/utils/providerConfigUtils";

interface CodexRelayLoginPanelProps {
  appId: AppId;
  onSubmit: (
    provider: Omit<Provider, "id"> & {
      providerKey?: string;
      suggestedDefaults?: OpenClawSuggestedDefaults;
      addToLive?: boolean;
      ensureClaudeDesktopOfficialSeed?: boolean;
    },
  ) => Promise<void> | void;
  onClose: () => void;
  onCustomConfig: () => void;
}

function tomlString(value: string): string {
  return JSON.stringify(value);
}

function toOpenAiBaseUrl(baseUrl: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, "");
  return trimmed.endsWith("/v1") ? trimmed : `${trimmed}/v1`;
}

function buildCodexConfig(
  providerName: string,
  baseUrl: string,
  defaultModel: string,
): string {
  return `model_provider = "custom"
model = ${tomlString(defaultModel)}
model_reasoning_effort = "high"
disable_response_storage = true

[model_providers.custom]
name = ${tomlString(providerName)}
base_url = ${tomlString(toOpenAiBaseUrl(baseUrl))}
wire_api = "chat"
requires_openai_auth = true`;
}

function normalizeCatalogFromModels(
  models: Array<{
    model?: string | null;
    displayName?: string | null;
    contextWindow?: number | null;
  }>,
): CodexCatalogModel[] {
  const seen = new Set<string>();
  return models
    .map((item) => ({
      model: String(item.model ?? "").trim(),
      displayName: String(item.displayName ?? item.model ?? "").trim(),
      contextWindow: item.contextWindow || undefined,
    }))
    .filter(
      (item) => item.model && !seen.has(item.model) && seen.add(item.model),
    );
}

function normalizeCatalog(result: RelaySyncResult): CodexCatalogModel[] {
  return normalizeCatalogFromModels(result.models);
}

function formatQuota(value?: number | null): string {
  if (value === undefined || value === null || Number.isNaN(value)) {
    return "-";
  }
  return value.toFixed(2).replace(/\.00$/, "");
}

function appLabel(appId: AppId): string {
  return APP_ICON_MAP[appId]?.label || appId;
}

function relayProviderKey(appId: AppId): string | undefined {
  if (appId !== "opencode" && appId !== "openclaw" && appId !== "hermes") {
    return undefined;
  }
  return `newapi-relay-${Date.now().toString(36)}`;
}

function getProviderConfigText(provider: Provider | undefined): string {
  const config = provider?.settingsConfig?.config;
  return typeof config === "string" ? config : "";
}

function getSavedRelayProvider(
  providers: Record<string, Provider>,
  currentProviderId: string,
): Provider | undefined {
  const allProviders = Object.values(providers);
  const current = allProviders.find(
    (provider) => provider.id === currentProviderId,
  );
  if (current?.meta?.providerType === "newapi_relay") return current;
  return allProviders.find(
    (provider) => provider.meta?.providerType === "newapi_relay",
  );
}

function getRelayBaseUrl(provider: Provider | undefined): string {
  if (!provider) return "";
  return (
    provider.meta?.relayBaseUrl ||
    provider.meta?.usage_script?.baseUrl ||
    provider.websiteUrl ||
    extractCodexBaseUrl(getProviderConfigText(provider)) ||
    ""
  ).trim();
}

function getRelayApiKey(provider: Provider | undefined): string {
  if (!provider) return "";
  const authKey = provider.settingsConfig?.auth?.OPENAI_API_KEY;
  if (typeof authKey === "string" && authKey.trim()) return authKey.trim();
  return extractCodexExperimentalBearerToken(getProviderConfigText(provider)) || "";
}

function getSavedRelayResult(
  providers: Record<string, Provider>,
  currentProviderId: string,
): RelaySyncResult | null {
  const provider = getSavedRelayProvider(providers, currentProviderId);
  const baseUrl = getRelayBaseUrl(provider).replace(/\/+$/, "");
  const apiKey = getRelayApiKey(provider);
  if (!provider || !baseUrl || !apiKey) return null;

  const models = normalizeCatalogFromModels(
    Array.isArray(provider.settingsConfig?.modelCatalog?.models)
      ? provider.settingsConfig.modelCatalog.models
      : [],
  );
  if (models.length === 0) {
    const configuredModel = extractCodexModelName(getProviderConfigText(provider));
    if (configuredModel) {
      models.push({ model: configuredModel, displayName: configuredModel });
    }
  }
  const relayAccount = provider.meta?.relayAccount || {};
  return {
    baseUrl,
    apiKey,
    accessToken: provider.meta?.usage_script?.accessToken || apiKey,
    account: {
      userId:
        relayAccount.userId ||
        provider.meta?.relayUserId ||
        provider.meta?.usage_script?.userId ||
        null,
      username: relayAccount.username || null,
      group: relayAccount.group || null,
      quota: relayAccount.quota ?? null,
      usedQuota: relayAccount.usedQuota ?? null,
      remaining: relayAccount.remaining ?? null,
    },
    models: models.map((model) => ({
      model: model.model,
      displayName: model.displayName,
      contextWindow:
        typeof model.contextWindow === "number"
          ? model.contextWindow
          : undefined,
    })),
  };
}

function buildRelayMeta(result: RelaySyncResult): ProviderMeta {
  const baseUrl = result.baseUrl.trim().replace(/\/+$/, "");
  const userId = result.account.userId?.trim() || undefined;
  return {
    providerType: "newapi_relay",
    apiFormat: "openai_chat",
    relayUserId: userId,
    relayBaseUrl: baseUrl,
    relayAccount: result.account,
    endpointAutoSelect: true,
    usage_script: {
      enabled: true,
      language: "javascript",
      code: "",
      templateType: TEMPLATE_TYPES.NEW_API,
      baseUrl,
      accessToken: result.accessToken || result.apiKey,
      userId,
      autoQueryInterval: 5,
      timeout: 10,
    },
    custom_endpoints: {
      [toOpenAiBaseUrl(baseUrl)]: {
        url: toOpenAiBaseUrl(baseUrl),
        addedAt: Date.now(),
      },
    },
  };
}

function orderedModels(
  models: CodexCatalogModel[],
  selectedModel: string,
): CodexCatalogModel[] {
  const selected = models.find((item) => item.model === selectedModel);
  if (!selected) return models;
  return [selected, ...models.filter((item) => item.model !== selectedModel)];
}

function buildProviderForApp(
  appId: AppId,
  result: RelaySyncResult,
  selectedModel: string,
  catalogModels: CodexCatalogModel[],
): Omit<Provider, "id"> & {
  providerKey?: string;
  suggestedDefaults?: OpenClawSuggestedDefaults;
  addToLive?: boolean;
} {
  const baseUrl = result.baseUrl.trim().replace(/\/+$/, "");
  const openAiBaseUrl = toOpenAiBaseUrl(baseUrl);
  const providerName = "中转站账号";
  const meta = buildRelayMeta(result);
  const providerKey = relayProviderKey(appId);
  const modelItems = orderedModels(
    catalogModels.length
      ? catalogModels
      : [{ model: selectedModel.trim(), displayName: selectedModel.trim() }],
    selectedModel,
  );
  const common = {
    name: providerName,
    websiteUrl: baseUrl,
    notes: result.account.username
      ? `New API: ${result.account.username}`
      : "New API 中转站账号登录",
    category: "custom" as const,
    addToLive: true,
    icon: "openai",
    iconColor: "#00A67E",
    meta,
  };

  switch (appId) {
    case "codex":
      return {
        ...common,
        settingsConfig: {
          auth: { OPENAI_API_KEY: result.apiKey },
          config: buildCodexConfig(providerName, baseUrl, selectedModel),
          modelCatalog: { models: modelItems },
        },
      };
    case "claude":
    case "claude-desktop":
      return {
        ...common,
        meta: {
          ...meta,
          apiKeyField: "ANTHROPIC_AUTH_TOKEN",
        },
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: openAiBaseUrl,
            ANTHROPIC_AUTH_TOKEN: result.apiKey,
            ANTHROPIC_MODEL: selectedModel,
            ANTHROPIC_DEFAULT_HAIKU_MODEL: selectedModel,
            ANTHROPIC_DEFAULT_SONNET_MODEL: selectedModel,
            ANTHROPIC_DEFAULT_OPUS_MODEL: selectedModel,
          },
        },
      };
    case "gemini":
      return {
        ...common,
        settingsConfig: {
          env: {
            GOOGLE_GEMINI_BASE_URL: openAiBaseUrl,
            GEMINI_API_KEY: result.apiKey,
            GEMINI_MODEL: selectedModel,
          },
        },
      };
    case "opencode":
      return {
        ...common,
        providerKey,
        settingsConfig: {
          npm: "@ai-sdk/openai-compatible",
          name: providerName,
          options: {
            baseURL: openAiBaseUrl,
            apiKey: result.apiKey,
          },
          models: Object.fromEntries(
            modelItems.map((item) => [
              item.model,
              {
                name: item.displayName || item.model,
                limit: item.contextWindow
                  ? { context: item.contextWindow }
                  : undefined,
              },
            ]),
          ),
        },
      };
    case "openclaw":
      return {
        ...common,
        providerKey,
        suggestedDefaults: {
          model: {
            primary: providerKey
              ? `${providerKey}/${selectedModel}`
              : selectedModel,
          },
          modelCatalog: {
            [selectedModel]: { alias: selectedModel },
          },
        },
        settingsConfig: {
          baseUrl: openAiBaseUrl,
          apiKey: result.apiKey,
          api: "openai-completions",
          models: modelItems.map((item) => ({
            id: item.model,
            name: item.displayName || item.model,
            contextWindow: item.contextWindow,
          })),
        },
      };
    case "hermes":
      return {
        ...common,
        providerKey,
        settingsConfig: {
          name: providerName,
          base_url: openAiBaseUrl,
          api_key: result.apiKey,
          api_mode: "chat_completions",
          models: modelItems.map((item) => ({
            id: item.model,
            name: item.displayName || item.model,
          })),
        },
      };
  }
}

export function CodexRelayLoginPanel({
  appId,
  onSubmit,
  onClose,
  onCustomConfig,
}: CodexRelayLoginPanelProps) {
  const { data: codexProvidersData } = useProvidersQuery("codex");
  const savedRelayResult = useMemo(
    () =>
      getSavedRelayResult(
        codexProvidersData?.providers ?? {},
        codexProvidersData?.currentProviderId ?? "",
      ),
    [codexProvidersData?.providers, codexProvidersData?.currentProviderId],
  );
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [syncResult, setSyncResult] = useState<RelaySyncResult | null>(null);
  const [selectedModel, setSelectedModel] = useState("");
  const [isLoggingIn, setIsLoggingIn] = useState(false);
  const [isAdding, setIsAdding] = useState(false);
  const [showLoginForm, setShowLoginForm] = useState(false);

  const effectiveResult = syncResult || savedRelayResult;
  const catalogModels = useMemo(
    () => (effectiveResult ? normalizeCatalog(effectiveResult) : []),
    [effectiveResult],
  );

  useEffect(() => {
    if (!effectiveResult) {
      setShowLoginForm(true);
      return;
    }
    setSelectedModel((current) => {
      if (current && catalogModels.some((item) => item.model === current)) {
        return current;
      }
      return catalogModels[0]?.model ?? "";
    });
    if (savedRelayResult && !syncResult) {
      setShowLoginForm(false);
    }
  }, [effectiveResult, catalogModels, savedRelayResult, syncResult]);

  const rechargeUrl = effectiveResult
    ? `${effectiveResult.baseUrl.replace(/\/+$/, "")}/topup`
    : "";
  const targetAppLabel = appLabel(appId);
  const canUseSavedRelay = Boolean(savedRelayResult && !syncResult);

  const handleLogin = async () => {
    setIsLoggingIn(true);
    try {
      const result = await relayApi.loginAndSync(username, password, true);
      setSyncResult(result);
      setShowLoginForm(false);
      const models = normalizeCatalog(result);
      setSelectedModel(models[0]?.model ?? "");
      if (models.length === 0) {
        toast.warning("登录成功，但没有读取到可用模型");
      } else {
        toast.success(`登录成功，已读取 ${models.length} 个模型`);
      }
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsLoggingIn(false);
    }
  };

  const handleAdd = async () => {
    if (!effectiveResult) {
      toast.error("请先在 Codex 登录中转站，或在此重新登录");
      setShowLoginForm(true);
      return;
    }
    if (!selectedModel.trim()) {
      toast.error("请先选择一个默认模型");
      return;
    }

    setIsAdding(true);
    try {
      await onSubmit(
        buildProviderForApp(appId, effectiveResult, selectedModel, catalogModels),
      );
      toast.success(`已添加中转站 ${targetAppLabel} 供应商`);
      onClose();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsAdding(false);
    }
  };

  return (
    <div className="mx-auto max-w-3xl space-y-6 glass rounded-xl border border-white/10 p-6">
      <div className="space-y-1">
        <h3 className="text-lg font-semibold text-foreground">
          中转站账号
        </h3>
        <p className="text-sm text-muted-foreground">
          {canUseSavedRelay
            ? `已复用 Codex 保存的中转站连接，可直接添加到 ${targetAppLabel}。`
            : `登录后自动读取账号余额、API Key 和可用模型，并添加到 ${targetAppLabel}。`}
        </p>
      </div>

      {showLoginForm && (
        <>
          <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
            <div className="space-y-2">
              <Label htmlFor="relay-username">账号</Label>
              <Input
                id="relay-username"
                value={username}
                onChange={(event) => setUsername(event.target.value)}
                placeholder="邮箱或用户名"
                autoComplete="username"
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="relay-password">密码</Label>
              <Input
                id="relay-password"
                type="password"
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                placeholder="中转站密码"
                autoComplete="current-password"
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    void handleLogin();
                  }
                }}
              />
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              onClick={handleLogin}
              disabled={isLoggingIn || !username.trim() || !password.trim()}
              className="gap-2"
            >
              {isLoggingIn ? (
                <Loader2 className="h-4 w-4 animate-spin" />
              ) : effectiveResult ? (
                <RefreshCw className="h-4 w-4" />
              ) : (
                <LogIn className="h-4 w-4" />
              )}
              {effectiveResult ? "重新同步" : "登录并同步"}
            </Button>
            <Button type="button" variant="outline" onClick={onCustomConfig}>
              自定义配置
            </Button>
          </div>
        </>
      )}

      {!showLoginForm && (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            className="gap-2"
            onClick={() => setShowLoginForm(true)}
          >
            <LogIn className="h-4 w-4" />
            重新登录
          </Button>
          <Button type="button" variant="outline" onClick={onCustomConfig}>
            自定义配置
          </Button>
        </div>
      )}

      {effectiveResult && (
        <Alert>
          <AlertTitle>
            {canUseSavedRelay ? "已复用 Codex 中转站" : "账号已登录"}
          </AlertTitle>
          <AlertDescription>
            <div className="grid gap-3 pt-2 md:grid-cols-4">
              <div>
                <div className="text-xs text-muted-foreground">用户</div>
                <div className="font-medium">
                  {effectiveResult.account.username ||
                    effectiveResult.account.userId ||
                    "-"}
                </div>
              </div>
              <div>
                <div className="text-xs text-muted-foreground">分组</div>
                <div className="font-medium">
                  {effectiveResult.account.group || "-"}
                </div>
              </div>
              <div>
                <div className="text-xs text-muted-foreground">余额</div>
                <div className="font-medium">
                  {formatQuota(effectiveResult.account.remaining)}
                </div>
              </div>
              <div>
                <div className="text-xs text-muted-foreground">模型</div>
                <div className="font-medium">{catalogModels.length}</div>
              </div>
            </div>
            {rechargeUrl && (
              <a
                href={rechargeUrl}
                target="_blank"
                rel="noreferrer"
                className="mt-3 inline-flex items-center gap-1 text-sm text-primary hover:underline"
              >
                充值
                <ExternalLink className="h-3.5 w-3.5" />
              </a>
            )}
          </AlertDescription>
        </Alert>
      )}

      {effectiveResult && catalogModels.length > 0 && (
        <div className="space-y-2">
          <Label htmlFor="relay-default-model">默认模型</Label>
          <select
            id="relay-default-model"
            value={selectedModel}
            onChange={(event) => setSelectedModel(event.target.value)}
            className="h-10 w-full rounded-md border border-input bg-background px-3 py-2 text-sm ring-offset-background focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2"
          >
            {catalogModels.map((item) => (
              <option key={item.model} value={item.model}>
                {item.displayName || item.model}
              </option>
            ))}
          </select>
        </div>
      )}

      <div className="flex justify-end gap-2 border-t border-border-default pt-4">
        <Button type="button" variant="outline" onClick={onClose}>
          取消
        </Button>
        <Button
          type="button"
          onClick={handleAdd}
          disabled={
            isAdding ||
            !effectiveResult ||
            catalogModels.length === 0 ||
            !selectedModel
          }
        >
          {isAdding && <Loader2 className="mr-2 h-4 w-4 animate-spin" />}
          添加到 {targetAppLabel}
        </Button>
      </div>
    </div>
  );
}