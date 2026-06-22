import { useEffect, useMemo, useState } from "react";
import { Check, ExternalLink, Loader2, LogIn, RefreshCw } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Badge } from "@/components/ui/badge";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { relayApi, providersApi, proxyApi } from "@/lib/api";
import type { AppId } from "@/lib/api";
import type { RelaySyncResult } from "@/lib/api/relay";
import { TEMPLATE_TYPES } from "@/config/constants";
import type { CodexCatalogModel, Provider } from "@/types";
import {
  extractCodexBaseUrl,
  extractCodexExperimentalBearerToken,
  extractCodexModelName,
  setCodexBaseUrl,
  setCodexModelName,
  setCodexWireApi,
  updateCodexExperimentalBearerToken,
} from "@/utils/providerConfigUtils";

interface CodexRelayModelSelectorProps {
  providers: Record<string, Provider>;
  currentProviderId: string;
  onCreate?: () => void;
  isLoading?: boolean;
}

function getCatalogModels(provider: Provider | undefined): CodexCatalogModel[] {
  const rawModels = provider?.settingsConfig?.modelCatalog?.models;
  if (!Array.isArray(rawModels)) return [];
  const seen = new Set<string>();
  return rawModels
    .map((item) => ({
      model: String(item?.model ?? "").trim(),
      displayName: String(item?.displayName ?? item?.model ?? "").trim(),
      contextWindow: item?.contextWindow,
    }))
    .filter(
      (item) => item.model && !seen.has(item.model) && seen.add(item.model),
    );
}

function findRelayProvider(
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

function getProviderConfigText(provider: Provider | undefined): string {
  const config = provider?.settingsConfig?.config;
  return typeof config === "string" ? config : "";
}

function getRelayBaseUrl(provider: Provider | undefined): string {
  if (!provider) return "";
  return (
    provider.meta?.relayBaseUrl ||
    provider.meta?.usage_script?.baseUrl ||
    extractCodexBaseUrl(getProviderConfigText(provider)) ||
    provider.websiteUrl ||
    ""
  );
}

function getApiKey(provider: Provider | undefined): string {
  if (!provider) return "";
  const authKey = provider.settingsConfig?.auth?.OPENAI_API_KEY;
  if (typeof authKey === "string" && authKey.trim()) return authKey.trim();
  const bearer = extractCodexExperimentalBearerToken(
    getProviderConfigText(provider),
  );
  return bearer?.trim() || "";
}

function getAccessToken(provider: Provider | undefined): string | undefined {
  const token = provider?.meta?.usage_script?.accessToken;
  return token?.trim() || undefined;
}

function formatQuota(value?: number | null): string {
  if (value === undefined || value === null || Number.isNaN(value)) {
    return "-";
  }
  return value.toFixed(2).replace(/\.00$/, "");
}

function getRelayUserId(provider: Provider | undefined): string | undefined {
  return (
    provider?.meta?.relayUserId?.trim() ||
    provider?.meta?.usage_script?.userId?.trim() ||
    undefined
  );
}

function orderModels(
  models: CodexCatalogModel[],
  selectedModel: string,
): CodexCatalogModel[] {
  const selected = models.find((item) => item.model === selectedModel);
  if (!selected) return models;
  return [selected, ...models.filter((item) => item.model !== selectedModel)];
}

function normalizeSyncedModels(
  models: Array<{
    model: string;
    displayName?: string | null;
    contextWindow?: number | null;
  }>,
): CodexCatalogModel[] {
  const seen = new Set<string>();
  return models
    .map((item) => ({
      model: item.model.trim(),
      displayName: item.displayName?.trim() || item.model.trim(),
      contextWindow: item.contextWindow || undefined,
    }))
    .filter(
      (item) => item.model && !seen.has(item.model) && seen.add(item.model),
    );
}

function toOpenAiBaseUrl(baseUrl: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, "");
  return trimmed.endsWith("/v1") ? trimmed : `${trimmed}/v1`;
}

function buildRefreshedRelayProvider(
  provider: Provider,
  result: RelaySyncResult,
  selectedModel: string,
  models: CodexCatalogModel[],
): Provider {
  const baseUrl = result.baseUrl.trim();
  const openAiBaseUrl = toOpenAiBaseUrl(baseUrl);
  const userId = result.account.userId?.trim() || undefined;
  const currentConfig = getProviderConfigText(provider);
  const nextConfig = updateCodexExperimentalBearerToken(
    setCodexWireApi(
      setCodexModelName(
        setCodexBaseUrl(currentConfig, openAiBaseUrl),
        selectedModel,
      ),
      "chat",
    ),
    result.apiKey,
  );

  return {
    ...provider,
    websiteUrl: baseUrl || provider.websiteUrl,
    notes: result.account.username
      ? `New API: ${result.account.username}`
      : provider.notes,
    meta: {
      ...provider.meta,
      providerType: "newapi_relay",
      apiFormat: "openai_chat",
      relayUserId: userId,
      relayBaseUrl: baseUrl,
      relayAccount: result.account,
      endpointAutoSelect: true,
      usage_script: {
        ...provider.meta?.usage_script,
        enabled: true,
        language: "javascript",
        code: provider.meta?.usage_script?.code || "",
        templateType: TEMPLATE_TYPES.NEW_API,
        baseUrl,
        accessToken: result.accessToken || result.apiKey,
        userId,
        autoQueryInterval: provider.meta?.usage_script?.autoQueryInterval ?? 5,
        timeout: provider.meta?.usage_script?.timeout ?? 10,
      },
      custom_endpoints: {
        ...provider.meta?.custom_endpoints,
        [openAiBaseUrl]: {
          url: openAiBaseUrl,
          addedAt: Date.now(),
        },
      },
    },
    settingsConfig: {
      ...provider.settingsConfig,
      auth: {
        ...provider.settingsConfig?.auth,
        OPENAI_API_KEY: result.apiKey,
      },
      config: nextConfig,
      modelCatalog: { models: orderModels(models, selectedModel) },
    },
  };
}

function buildUpdatedProvider(
  provider: Provider,
  selectedModel: string,
  models: CodexCatalogModel[],
): Provider {
  const currentConfig = getProviderConfigText(provider);
  const nextConfig = setCodexWireApi(
    setCodexModelName(currentConfig, selectedModel),
    "chat",
  );
  return {
    ...provider,
    meta: {
      ...provider.meta,
      providerType: "newapi_relay",
      apiFormat: "openai_chat",
    },
    settingsConfig: {
      ...provider.settingsConfig,
      config: nextConfig,
      modelCatalog: { models: orderModels(models, selectedModel) },
    },
  };
}

export function CodexRelayModelSelector({
  providers,
  currentProviderId,
  onCreate,
  isLoading = false,
}: CodexRelayModelSelectorProps) {
  const queryClient = useQueryClient();
  const relayProvider = useMemo(
    () => findRelayProvider(providers, currentProviderId),
    [providers, currentProviderId],
  );
  const catalogModels = useMemo(
    () => getCatalogModels(relayProvider),
    [relayProvider],
  );
  const configuredModel = extractCodexModelName(
    getProviderConfigText(relayProvider),
  );
  const [selectedModel, setSelectedModel] = useState("");
  const [isSyncing, setIsSyncing] = useState(false);
  const [isApplying, setIsApplying] = useState(false);
  const [showRefreshLogin, setShowRefreshLogin] = useState(false);
  const [refreshUsername, setRefreshUsername] = useState("");
  const [refreshPassword, setRefreshPassword] = useState("");
  const [isRefreshingKey, setIsRefreshingKey] = useState(false);

  useEffect(() => {
    const nextModel =
      (configuredModel &&
      catalogModels.some((item) => item.model === configuredModel)
        ? configuredModel
        : catalogModels[0]?.model) || "";
    setSelectedModel(nextModel);
  }, [configuredModel, catalogModels]);

  const activeModels = catalogModels.length;
  const relayBaseUrl = getRelayBaseUrl(relayProvider);
  const relayAccount = relayProvider?.meta?.relayAccount;
  const relayBalance = formatQuota(relayAccount?.remaining);
  const rechargeUrl = relayBaseUrl
    ? `${relayBaseUrl.replace(/\/+$/, "")}/topup`
    : "";
  const isCurrentRelay = relayProvider?.id === currentProviderId;

  const refreshProviders = async () => {
    await queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    await queryClient.invalidateQueries({ queryKey: ["providers"] });
    await queryClient.invalidateQueries({
      queryKey: ["currentProvider", "codex"],
    });
  };

  const handleSync = async () => {
    if (!relayProvider) return;
    const apiKey = getApiKey(relayProvider);
    if (!relayBaseUrl || !apiKey) {
      toast.error("未找到已保存的中转站凭证，请重新登录");
      return;
    }

    setIsSyncing(true);
    try {
      const result = await relayApi.syncModels({
        baseUrl: relayBaseUrl,
        apiKey,
        accessToken: getAccessToken(relayProvider),
        userId: getRelayUserId(relayProvider),
      });
      const syncedModels = normalizeSyncedModels(result.models);
      if (syncedModels.length === 0) {
        toast.warning("没有读取到可用模型");
        return;
      }
      const nextSelected = syncedModels.some(
        (item) => item.model === selectedModel,
      )
        ? selectedModel
        : syncedModels[0].model;
      const updatedProvider = buildUpdatedProvider(
        relayProvider,
        nextSelected,
        syncedModels,
      );
      await providersApi.update(updatedProvider, "codex" as AppId);
      setSelectedModel(nextSelected);
      await refreshProviders();
      toast.success(`已同步 ${syncedModels.length} 个模型`);
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsSyncing(false);
    }
  };

  const handleRefreshKey = async () => {
    if (!relayProvider) return;
    if (!refreshUsername.trim() || !refreshPassword.trim()) {
      toast.error("请输入中转站账号和密码");
      return;
    }

    setIsRefreshingKey(true);
    try {
      const result = await relayApi.loginAndSync(
        refreshUsername,
        refreshPassword,
      );
      const syncedModels = normalizeSyncedModels(result.models);
      if (syncedModels.length === 0) {
        toast.warning("登录成功，但没有读取到可用模型");
        return;
      }
      const nextSelected = syncedModels.some(
        (item) => item.model === selectedModel,
      )
        ? selectedModel
        : syncedModels[0].model;
      const updatedProvider = buildRefreshedRelayProvider(
        relayProvider,
        result,
        nextSelected,
        syncedModels,
      );
      await providersApi.update(updatedProvider, "codex" as AppId);
      setSelectedModel(nextSelected);
      setShowRefreshLogin(false);
      setRefreshPassword("");
      await refreshProviders();
      toast.success("中转站 Key 已刷新，模型列表已更新");
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsRefreshingKey(false);
    }
  };
  const handleApply = async () => {
    if (!relayProvider || !selectedModel) return;
    if (
      relayProvider.meta?.providerType === "newapi_relay" &&
      !getApiKey(relayProvider)
    ) {
      setShowRefreshLogin(true);
      toast.error("中转站 API Key 缺失，请先重新登录/刷新 Key");
      return;
    }
    setIsApplying(true);
    try {
      const updatedProvider = buildUpdatedProvider(
        relayProvider,
        selectedModel,
        catalogModels,
      );
      await providersApi.update(updatedProvider, "codex" as AppId);
      await providersApi.switch(updatedProvider.id, "codex" as AppId);
      const isProxyRunning = await proxyApi.isProxyRunning();
      if (!isProxyRunning) {
        await proxyApi.startProxyServer();
      }
      await proxyApi.setProxyTakeoverForApp("codex", true);
      await refreshProviders();
      await queryClient.invalidateQueries({ queryKey: ["proxyStatus"] });
      await queryClient.invalidateQueries({ queryKey: ["proxyRunning"] });
      await queryClient.invalidateQueries({
        queryKey: ["proxyTakeoverStatus"],
      });
      toast.success("已应用到 Codex，本地路由已启动");
    } catch (error) {
      toast.error(String(error));
    } finally {
      setIsApplying(false);
    }
  };

  if (isLoading) {
    return (
      <div className="mt-4 rounded-lg border border-dashed border-muted-foreground/40 bg-muted/40 h-40" />
    );
  }

  if (!relayProvider) {
    return (
      <div className="mt-4 flex flex-col items-center justify-center rounded-lg border border-dashed border-border p-10 text-center">
        <div className="mb-4 flex h-14 w-14 items-center justify-center rounded-full bg-muted">
          <LogIn className="h-6 w-6 text-muted-foreground" />
        </div>
        <h3 className="text-lg font-semibold">中转站未登录</h3>
        <p className="mt-2 max-w-lg text-sm text-muted-foreground">
          登录后会自动同步 API Key 和可用模型。
        </p>
        {onCreate && (
          <Button className="mt-6 gap-2" onClick={onCreate}>
            <LogIn className="h-4 w-4" />
            登录中转站
          </Button>
        )}
      </div>
    );
  }

  return (
    <div className="mt-4">
      <Card className="rounded-lg border-border-default bg-card/95 shadow-none">
        <CardHeader className="space-y-3">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="space-y-1">
              <CardTitle className="text-xl">中转站模型选择</CardTitle>
              <CardDescription>{relayProvider.name}</CardDescription>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              {isCurrentRelay && <Badge variant="secondary">当前使用</Badge>}
              <Badge variant="outline">{activeModels} 个模型</Badge>
            </div>
          </div>
        </CardHeader>
        <CardContent className="space-y-5">
          <div className="grid gap-3 md:grid-cols-[1fr_auto_auto_auto] md:items-end">
            <div className="space-y-2">
              <div className="text-sm font-medium">模型</div>
              <Select
                value={selectedModel}
                onValueChange={setSelectedModel}
                disabled={catalogModels.length === 0}
              >
                <SelectTrigger className="h-10">
                  <SelectValue placeholder="没有可用模型" />
                </SelectTrigger>
                <SelectContent className="max-h-80">
                  {catalogModels.map((item) => (
                    <SelectItem key={item.model} value={item.model}>
                      {item.displayName || item.model}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <Button
              type="button"
              variant="outline"
              className="gap-2"
              onClick={() => setShowRefreshLogin((open) => !open)}
              disabled={isSyncing || isApplying || isRefreshingKey}
            >
              <LogIn className="h-4 w-4" />
              重新登录/刷新 Key
            </Button>
            <Button
              type="button"
              variant="outline"
              className="gap-2"
              onClick={handleSync}
              disabled={isSyncing || isApplying || isRefreshingKey}
            >
              {isSyncing ? (
                <Loader2 className="h-4 w-4 animate-spin" />
              ) : (
                <RefreshCw className="h-4 w-4" />
              )}
              同步模型
            </Button>
            <Button
              type="button"
              className="gap-2"
              onClick={handleApply}
              disabled={
                !selectedModel || isSyncing || isApplying || isRefreshingKey
              }
            >
              {isApplying ? (
                <Loader2 className="h-4 w-4 animate-spin" />
              ) : (
                <Check className="h-4 w-4" />
              )}
              应用到 Codex
            </Button>
          </div>

          {showRefreshLogin && (
            <div className="grid gap-3 rounded-lg border border-border bg-muted/30 p-4 md:grid-cols-[1fr_1fr_auto] md:items-end">
              <div className="space-y-2">
                <Label htmlFor="relay-refresh-username">账号</Label>
                <Input
                  id="relay-refresh-username"
                  value={refreshUsername}
                  onChange={(event) => setRefreshUsername(event.target.value)}
                  placeholder="邮箱或用户名"
                  autoComplete="username"
                />
              </div>
              <div className="space-y-2">
                <Label htmlFor="relay-refresh-password">密码</Label>
                <Input
                  id="relay-refresh-password"
                  type="password"
                  value={refreshPassword}
                  onChange={(event) => setRefreshPassword(event.target.value)}
                  placeholder="中转站密码"
                  autoComplete="current-password"
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      void handleRefreshKey();
                    }
                  }}
                />
              </div>
              <Button
                type="button"
                className="gap-2"
                onClick={handleRefreshKey}
                disabled={
                  isRefreshingKey ||
                  isSyncing ||
                  isApplying ||
                  !refreshUsername.trim() ||
                  !refreshPassword.trim()
                }
              >
                {isRefreshingKey ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : (
                  <RefreshCw className="h-4 w-4" />
                )}
                刷新 Key
              </Button>
            </div>
          )}
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm text-muted-foreground">
            <span className="truncate">
              {relayBaseUrl || "未读取到中转站地址"}
            </span>
            {relayBaseUrl && (
              <a
                href={relayBaseUrl}
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1 text-primary hover:underline"
              >
                打开中转站
                <ExternalLink className="h-3.5 w-3.5" />
              </a>
            )}
            {rechargeUrl && (
              <a
                href={rechargeUrl}
                target="_blank"
                rel="noreferrer"
                className="inline-flex items-center gap-1 text-primary hover:underline"
              >
                充值
                <ExternalLink className="h-3.5 w-3.5" />
              </a>
            )}
            <span>余额：{relayBalance}</span>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
