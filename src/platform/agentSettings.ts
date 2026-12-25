/** Settings › Agents, with defaults filled in (mirrors `ide-core::settings` defaults). */
import type { AgentSettings } from "@/bindings";

type ResolvedAgentSettings = Required<AgentSettings>;

/** Settings › Agents › General: default and bounds for `agents.idleReleaseMinutes` (0 = never release on idle). */
const DEFAULT_AGENT_IDLE_RELEASE_MINUTES = 5;
export const AGENT_IDLE_RELEASE_LIMITS = { min: 0, max: 1440 };

export const DEFAULT_AGENT_SETTINGS: ResolvedAgentSettings = {
  showContextUsage: true,
  showWorkTime: true,
  showUsageLimits: true,
  showCost: false,
  showClaudeStatusLine: false,
  smoothText: true,
  fitWindowWidth: false,
  optimizePromptButton: true,
  dictationButton: true,
  readAloudVoice: "",
  readAloudSpeed: "normal",
  readRepliesAloud: false,
  chatUseUiFont: true,
  chatFontFamily: "Inter",
  chatFontFallback: "",
  chatFontSize: 13,
  codeUseDefaultFont: true,
  codeFontFamily: "JetBrains Mono",
  codeFontFallback: "",
  codeFontSize: 13,
  thinking: "auto",
  toolCalls: "grouped",
  expandToolOutput: false,
  sendWith: "enter",
  whileRunning: "queue",
  attachOpenFile: true,
  newTaskApprovals: "bypass",
  networkRetryWindow: "1h",
  resumeInterrupted: "ask",
  confirmTerminateOnClose: true,
  idleReleaseMinutes: DEFAULT_AGENT_IDLE_RELEASE_MINUTES,
  defaults: {},
  customModels: {},
  mcpServers: {},
  mcpRegistryUrl: "",
  skills: {},
  memory: {
    providers: {},
  },
  plugins: {
    marketplaces: [],
    entries: {},
  },
  automations: {
    autoStartService: false,
    keepAliveInBackground: true,
    keepRemoteDaemonAlive: true,
    preventSleep: "ac",
    misfirePolicy: "runOnce",
    autoCleanWorktrees: true,
    maxDirtyWorktrees: 5,
  },
  swarm: { machines: {}, memberModels: {}, memberEfforts: {} },
  observability: {
    enabled: true,
    deadWeightMinSessions: 3,
    otlpEndpoint: "",
    otlpHeaders: {},
  },
};
