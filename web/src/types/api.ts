export type TabId =
  | "dashboard"
  | "workbench"
  | "text"
  | "audio"
  | "review"
  | "lists"
  | "policies"
  | "audit"
  | "jobs"
  | "admin"
  | "settings"
  | "apidocs";

export type Decision = "pass" | "review" | "block";
export type TrustLevel = "new" | "normal" | "trusted";
export type Strictness = "lenient" | "standard" | "strict";
export type ReviewPolicy =
  | "flag_only"
  | "allow_and_review"
  | "hold_and_review"
  | "sync_pass"
  | "sync_block";
export type AuditMode = "fast" | "balanced" | "full" | "custom";

export interface ProjectRecord {
  id: number;
  slug: string;
  name: string;
  default_profile: string;
  evidence_mode: "none" | "thumb_blur" | "compressed" | string;
  api_key_prefix?: string | null;
  retention_days: number;
  created_at: number;
  updated_at?: number;
}

export interface UserRecord {
  id: number;
  username: string;
  display_name: string;
  role: "admin" | "reviewer" | "viewer" | string;
  project_ids: number[];
  disabled: boolean;
  created_at: number;
  last_login_at?: number | null;
}

export interface AuthState {
  auth_required: boolean;
  setup_needed: boolean;
  authenticated: boolean;
  mode: "open" | "none" | "session" | "project_key" | "env_key" | string;
  user?: UserRecord | null;
  project?: Partial<ProjectRecord> | null;
  projects: ProjectRecord[];
}

export interface StoreStats {
  audit_total: number;
  pass_count: number;
  review_count: number;
  block_count: number;
  pending_reviews: number;
  blacklist_count: number;
  whitelist_count: number;
  cache_count: number;
  evidence_count?: number;
  active_jobs?: number;
}

export interface HealthResponse {
  status: string;
  version: string;
  inference_count: number;
  cleanup_interval?: number;
  providers: string[];
  model_type: string;
  model_name: string;
  input_size?: number;
  layout?: string;
  labels?: string[];
  dynamic_batch?: boolean;
  cascade_enabled: boolean;
  cascade_fast?: string | null;
  cascade_refine?: string | null;
  cascade_threshold?: number | null;
  l2_enabled: boolean;
  l2_model?: string | null;
  cloud_enabled: boolean;
  cloud_configured: boolean;
  review_callback_configured: boolean;
  evidence_backend: string;
  evidence_s3_configured: boolean;
  db_backend?: string;
  db_clustered?: boolean;
  redis_enabled?: boolean;
  redis_connected?: boolean;
  config_sync_mode?: string;
  config_version?: number;
  ocr_enabled: boolean;
  ocr_ready: boolean;
  ocr_dict_len: number;
  ocr_providers: string[];
  qr_enabled: boolean;
  asr_enabled: boolean;
  asr_ready: boolean;
  asr_backend: string;
  asr_threads: number;
  asr_optimizations: string[];
  guard_enabled?: boolean;
  guard_ready?: boolean;
  guard_model?: string | null;
  guard_device?: string | null;
  guard_providers?: string[];
  injection_enabled?: boolean;
  injection_ready?: boolean;
  injection_model?: string | null;
  injection_device?: string | null;
  injection_providers?: string[];
  active_jobs: number;
  projects_count: number;
  users_count: number;
  offline: boolean;
  auth_required: boolean;
  profiles_count: number;
  wordlists_count: number;
  store_stats?: StoreStats | null;
  device: string;
}

export interface PolicyThresholds {
  fast_escalate: number;
  review: number;
  block: number;
  max_dhash_distance?: number;
}

export interface PolicyActions {
  pass: string;
  review: string;
  block: string;
  gray_zone_trusted: string;
  text_review: string;
  text_block: string;
}

export interface TrustAdjust {
  new_review_delta: number;
  trusted_review_delta: number;
  trusted_block_to_review: boolean;
}

export interface GuardPolicyConfig {
  enabled?: boolean | null;
  review_threshold?: number | null;
  block_threshold?: number | null;
  injection_enabled?: boolean | null;
  injection_review_threshold?: number | null;
  injection_block_threshold?: number | null;
  ignore_codes?: string[];
  block_codes?: string[];
  policy_prompt?: string;
}

export interface PolicyProfile {
  name: string;
  display_name: string;
  description?: string;
  policy_mode?: string;
  thresholds: PolicyThresholds;
  actions?: PolicyActions;
  wordlists: string[];
  allowlists: string[];
  review_policy?: ReviewPolicy;
  strictness?: Strictness;
  audit_mode?: AuditMode;
  ocr_max_frames?: number | null;
  review_sla_secs?: number;
  review_timeout_action?: string;
  enable_regex_rules?: boolean;
  block_contact_info?: boolean;
  l2_enabled?: boolean;
  l2_trigger?: string;
  l2_text_auto?: boolean;
  l2_rubric?: string;
  downgrade_llm_block_to_review?: boolean;
  trust_adjust?: TrustAdjust;
  cloud_scene?: string | null;
  cache_ttl_secs?: number;
  spam_repeat_threshold?: number;
  guard?: GuardPolicyConfig;
}

export interface WordlistPack {
  name: string;
  block: string[];
  review: string[];
  white: string[];
}

export interface TextHit {
  kind: string;
  rule: string;
  pack?: string;
  snippet: string;
  suppressed?: boolean;
  position?: number;
  note?: string;
}

export interface GuardRiskItem {
  code: string;
  label: string;
  label_zh: string;
  prob: number;
  ignored?: boolean;
}

export interface GuardResult {
  model: string;
  safe_prob: number;
  unsafe_prob: number;
  raw_unsafe_prob?: number;
  ignored_codes?: string[];
  policy_applied?: boolean;
  top_code: string;
  top_label: string;
  top_label_zh: string;
  top_risks: GuardRiskItem[];
  decision: string;
  truncated?: boolean;
  token_count?: number;
  elapsed_ms?: number;
}

export interface InjectionResult {
  model: string;
  label: string;
  injection_prob: number;
  safe_prob: number;
  decision: string;
  truncated?: boolean;
  token_count?: number;
  elapsed_ms?: number;
}

export interface OcrResult {
  ocr_enabled?: boolean;
  qr_enabled?: boolean;
  ocr_texts?: string[];
  ocr_full_text?: string;
  qr_contents?: string[];
  text_decision?: string;
  text_risk_score?: number;
  hits?: TextHit[];
  suppressed_hits?: TextHit[];
  guard_result?: GuardResult | null;
  scan_ms?: number;
  frame_time?: number;
  frames_requested?: number;
  frames_scanned?: number;
  frames_skipped_dup?: number;
  early_stopped?: boolean;
  frame_results?: Array<{
    time: number;
    skipped_dup?: boolean;
    ocr_text?: string;
    qr_contents?: string[];
    hit_block?: boolean;
  }>;
}

export interface SubtitleResult {
  has_subtitles?: boolean;
  cue_count?: number;
  full_text?: string;
  extract_ms?: number;
  text_decision?: string;
  text_risk_score?: number;
  hits?: TextHit[];
  guard_result?: GuardResult | null;
  matched_times?: Array<{ rule: string; snippet: string; time: number }>;
}

export interface AudioResult {
  has_audio?: boolean;
  transcript?: string;
  language?: string;
  duration_secs?: number;
  elapsed_ms?: number;
  rtf?: number;
  text_decision?: string;
  text_risk_score?: number;
  hits?: TextHit[];
  suppressed_hits?: TextHit[];
  guard_result?: GuardResult | null;
  asr_elapsed_ms?: number;
  asr_encode_ms?: number;
  asr_decode_ms?: number;
  asr_rtf?: number;
  asr_backend?: string;
  asr_optimizations?: string[];
}

export interface L2Review {
  decision: string;
  category?: string;
  confidence?: number;
  reason?: string;
  model?: string;
  elapsed_ms?: number;
  error?: string;
}

export interface CloudReview {
  provider?: string;
  decision?: string;
  request_id?: string;
  reason?: string;
  skipped?: boolean;
  error?: string;
}

export interface VideoFrame {
  time: number;
  labels: Record<string, number>;
  risk_score?: number;
}

export interface VideoMetadata {
  duration?: number;
  fps?: number;
  processed_frames?: number;
  total_frames?: number;
  full_coverage?: boolean;
  width?: number;
  height?: number;
}

export interface ClassifyResult {
  labels?: Record<string, number>;
  average?: Record<string, number>;
  max?: Record<string, number>;
  top_k?: VideoFrame[];
  frames?: VideoFrame[];
  metadata?: VideoMetadata;
  risk_score: number;
  l1_risk_score?: number;
  decision: string;
  raw_decision?: string;
  strictness?: Strictness;
  action: string;
  review_policy?: string;
  audit_mode?: string;
  channels_used?: Record<string, boolean | number>;
  l1_decision?: string;
  stage: string;
  origin_stage?: string;
  tiles_checked?: number;
  model?: string;
  elapsed_ms?: number;
  inference_ms?: number;
  cache_hit?: boolean;
  list_match?: { match_mode?: string; distance?: number; entry?: HashListEntry };
  ocr_result?: OcrResult | null;
  subtitle_result?: SubtitleResult | null;
  audio_result?: AudioResult | null;
  l2_review?: L2Review | null;
  cloud_review?: CloudReview | null;
  sha256?: string;
  dhash?: string | null;
  profile?: string;
  wordlists?: string[];
  allowlists?: string[];
  project_id?: number;
  project_slug?: string;
  trust_level?: string;
  policy_mode?: string;
  audit_id?: number | null;
  evidence_url?: string | null;
  review_id?: number | null;
  review_deduped?: boolean;
  review_hit_count?: number | null;
  review_expires_at?: number | null;
  // Text / Audio specific fields
  dry_run?: boolean;
  deterministic?: boolean;
  normalized_text?: string;
  normalized_hash?: string;
  chunks_checked?: number;
  recent_dup_count?: number;
  hits?: TextHit[];
  suppressed_hits?: TextHit[];
  guard_result?: GuardResult | null;
  injection_result?: InjectionResult | null;
  has_audio?: boolean;
  transcript?: string;
  language?: string;
  duration_secs?: number;
  asr_elapsed_ms?: number;
  asr_encode_ms?: number;
  asr_decode_ms?: number;
  asr_rtf?: number;
  asr_backend?: string;
  asr_optimizations?: string[];
  [key: string]: unknown;
}

export interface HashListEntry {
  id: number;
  kind: "block" | "white" | string;
  sha256?: string | null;
  dhash?: string | null;
  media_type: string;
  profile: string;
  reason: string;
  source: string;
  created_at: number;
  expires_at?: number | null;
  project_id?: number;
}

export interface ReviewQueueItem {
  id: number;
  audit_id?: number | null;
  media_type: string;
  sha256: string;
  dhash?: string | null;
  profile: string;
  trust_level: string;
  risk_score: number;
  reason: string;
  status: string;
  ts?: number;
  created_at?: number;
  resolved_by?: string | null;
  resolved_at?: number | null;
  resolution_note?: string | null;
  hit_count?: number;
  last_seen_at?: number | null;
  last_hit_at?: number | null;
  expires_at?: number | null;
  timeout_action?: string | null;
  project_id?: number;
  evidence_id?: number | null;
  evidence_url?: string | null;
}

export interface AuditLogEntry {
  id: number;
  ts: number;
  media_type: string;
  sha256: string;
  dhash?: string | null;
  profile: string;
  trust_level: string;
  decision: string;
  raw_decision?: string;
  strictness?: Strictness;
  action: string;
  l1_decision?: string | null;
  risk_score: number;
  stage: string;
  model?: string | null;
  cloud_request_id?: string | null;
  summary_json?: string;
  project_id?: number;
  actor?: string;
  evidence_id?: number | null;
  evidence_url?: string | null;
}

export interface EvidenceAccessLog {
  id: number;
  ts: number;
  evidence_id: number;
  audit_id: number;
  project_id: number;
  actor: string;
  action: string;
}

export interface JobSnapshotItem {
  id: string;
  source: string;
  project_id: number;
  project_slug: string;
  actor: string;
  media_type: string;
  label: string;
  profile: string;
  status: string;
  stage: string;
  decision?: string | null;
  action?: string | null;
  risk_score?: number | null;
  error?: string | null;
  started_at: number;
  finished_at?: number | null;
  elapsed_ms?: number | null;
  audit_id?: number | null;
}

export interface JobsResponse {
  active_count: number;
  queued_count: number;
  running_count: number;
  max_concurrency: number;
  jobs: JobSnapshotItem[];
  total: number;
}

export interface DashboardBucket {
  ts: number;
  total: number;
  pass: number;
  review: number;
  block: number;
}

export interface NamedCount {
  key: string;
  count: number;
}

export interface DashboardAlert {
  id: number;
  ts: number;
  media_type: string;
  profile: string;
  decision: string;
  risk_score: number;
  stage: string;
  project_id?: number;
  evidence_id?: number | null;
  sha256?: string;
}

export interface DashboardResponse {
  totals: StoreStats;
  metrics: {
    days: number;
    now_ts: number;
    window_total: number;
    window_pass: number;
    window_review: number;
    window_block: number;
    avg_risk: number;
    expired_reviews: number;
    series: DashboardBucket[];
    by_modality: NamedCount[];
    by_stage: NamedCount[];
    recent_alerts: DashboardAlert[];
  };
}

export interface SystemSettings {
  evidence_backend: "local" | "s3" | string;
  evidence_local_dir: string;
  evidence_scope?: "all" | "flagged" | string;
  evidence_pass_retention_days?: number;
  oss_endpoint: string;
  oss_bucket: string;
  oss_region: string;
  oss_prefix: string;
  oss_access_key: string;
  has_oss_secret: boolean;
  audit_retention_days: number;
  require_auth: boolean;
  l2_enabled: boolean;
  l2_url: string;
  l2_model: string;
  l2_mode: string;
  l2_trigger: string;
  review_callback_url: string;
  has_review_callback_token: boolean;
  cloud_webhook_url: string;
  has_cloud_webhook_token: boolean;
  ocr_enabled: boolean;
  qr_enabled: boolean;
  ocr_model_dir: string;
  asr_enabled: boolean;
  asr_model_dir: string;
  asr_threads: number;
  guard_enabled?: boolean;
  guard_model_dir?: string;
  guard_review_threshold?: number;
  guard_block_threshold?: number;
  injection_enabled?: boolean;
  injection_model_dir?: string;
  injection_review_threshold?: number;
  injection_block_threshold?: number;
}

export interface SettingsSystemInfo {
  version: string;
  offline: boolean;
  device: string;
  providers: string[];
  model_name: string;
  cascade_enabled: boolean;
  cascade_fast?: string | null;
  cascade_refine?: string | null;
  cascade_threshold?: number | null;
  env_api_key_set: boolean;
  users_count: number;
  projects_count: number;
  db_path: string;
  db_backend?: string;
  db_clustered?: boolean;
  redis_enabled?: boolean;
  redis_connected?: boolean;
  config_sync_mode?: string;
  config_version?: number;
  policy_dir?: string | null;
  wordlist_dir?: string | null;
  ocr_ready: boolean;
  ocr_dict_len: number;
  ocr_providers: string[];
  asr_ready: boolean;
  asr_backend: string;
  asr_threads: number;
  asr_optimizations: string[];
  guard_ready?: boolean;
  guard_model?: string | null;
  guard_device?: string | null;
  guard_providers?: string[];
  injection_ready?: boolean;
  injection_model?: string | null;
  injection_device?: string | null;
  injection_providers?: string[];
}

export interface SettingsResponse {
  settings: SystemSettings;
  system: SettingsSystemInfo;
}

export interface OpenApiSpec {
  openapi: string;
  info: { title: string; version: string; description?: string };
  tags?: Array<{ name: string; description?: string }>;
  components?: {
    schemas?: Record<string, Record<string, unknown>>;
    parameters?: Record<string, Record<string, unknown>>;
  };
  paths: Record<string, Record<string, OpenApiOperation>>;
}

export interface OpenApiOperation {
  tags?: string[];
  summary?: string;
  description?: string;
  security?: Array<Record<string, string[]>>;
  parameters?: Array<Record<string, unknown>>;
  requestBody?: {
    required?: boolean;
    content?: Record<string, { schema?: Record<string, unknown> }>;
  };
  responses?: Record<
    string,
    {
      description?: string;
      content?: Record<string, { example?: unknown; schema?: Record<string, unknown> }>;
    }
  >;
}

export interface WorkbenchItem {
  id: number;
  file: File;
  kind: "img" | "vid";
  url: string;
  thumbUrl?: string;
  status: "queued" | "running" | "done" | "error";
  data: ClassifyResult | null;
  err: string | null;
  wallMs: number;
  kfThumbs: Record<string, string>;
}
