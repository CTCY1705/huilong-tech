import { invoke } from "@tauri-apps/api/core";

export interface RelayCatalogModel {
  model: string;
  displayName?: string | null;
  contextWindow?: number | null;
}

export interface RelayAccountInfo {
  userId?: string | null;
  username?: string | null;
  group?: string | null;
  quota?: number | null;
  usedQuota?: number | null;
  remaining?: number | null;
}

export interface RelaySyncResult {
  baseUrl: string;
  apiKey: string;
  accessToken: string;
  account: RelayAccountInfo;
  models: RelayCatalogModel[];
}

export interface RelayModelsSyncResult {
  baseUrl: string;
  models: RelayCatalogModel[];
}

export const relayApi = {
  async loginAndSync(
    username: string,
    password: string,
    persistCodexProvider = true,
  ): Promise<RelaySyncResult> {
    return invoke("relay_login_and_sync", {
      username,
      password,
      persistCodexProvider,
    });
  },

  async syncModels(params: {
    baseUrl: string;
    apiKey: string;
    accessToken?: string | null;
    userId?: string | null;
  }): Promise<RelayModelsSyncResult> {
    return invoke("relay_sync_models", params);
  },
};
