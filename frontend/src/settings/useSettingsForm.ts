import { useState, useEffect, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";

// ─── Settings model ─────────────────────────────────────────────────────────

export interface AppSettings {
  // Chat LLM
  chat_api_key: string;
  chat_endpoint: string;
  chat_model: string;
  chat_timeout_secs: number | null;
  chat_thinking: boolean;
  // Write LLM
  write_api_key: string;
  write_endpoint: string;
  write_model: string;
  write_timeout_secs: number | null;
  // Director LLM
  director_api_key: string;
  director_endpoint: string;
  director_model: string;
  director_timeout_secs: number | null;
  director_max_retries: number;
  director_retry_delay_ms: number;
  // State LLM
  state_api_key: string;
  state_endpoint: string;
  state_model: string;
  state_timeout_secs: number | null;
  state_max_retries: number;
  state_retry_delay_ms: number;
  // Tool Budget
  max_tool_iterations: number;
  max_tool_calls_per_iteration: number;
  hard_cap: number;
  decay_factor: number;
  // Long-term evolution
  divergence_threshold: number;
  role_anchor_unlock_turn: number;
  // Turn windows
  user_turn_window: number;
  char_turn_window: number;
  reply_order: string;
  // World name shown in the top bar; empty string = show nothing.
  world_name: string;
  // Memory
  retrieval_threshold: number;
  cooldown_turns: number;
  show_attribution: boolean;
  // UI
  theme: string;
  font_size: string;
  chat_style: string;
}

export const defaultSettings: AppSettings = {
  chat_api_key: "",
  chat_endpoint: "",
  chat_model: "",
  chat_timeout_secs: 120,
  chat_thinking: false,
  write_api_key: "",
  write_endpoint: "",
  write_model: "",
  write_timeout_secs: null,
  director_api_key: "",
  director_endpoint: "",
  director_model: "",
  director_timeout_secs: null,
  director_max_retries: 3,
  director_retry_delay_ms: 500,
  state_api_key: "",
  state_endpoint: "",
  state_model: "",
  state_timeout_secs: null,
  state_max_retries: 3,
  state_retry_delay_ms: 500,
  max_tool_iterations: 3,
  max_tool_calls_per_iteration: 4,
  hard_cap: 8,
  decay_factor: 0.7,
  divergence_threshold: 10,
  role_anchor_unlock_turn: 50,
  user_turn_window: 20,
  char_turn_window: 20,
  reply_order: "natural",
  world_name: "",
  retrieval_threshold: 0.7,
  cooldown_turns: 5,
  show_attribution: true,
  theme: "dark",
  font_size: "base",
  chat_style: "bubbles",
};

// ─── Hook ───────────────────────────────────────────────────────────────────

export function useSettingsForm(onSave: (settings: AppSettings) => void) {
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    invoke<AppSettings>("get_settings").then((s) => {
      setSettings(s);
      setLoading(false);
    }).catch(() => setLoading(false));
  }, []);

  const update = useCallback(
    (key: keyof AppSettings, value: string | number | boolean | null) => {
      setSettings(prev => ({ ...prev, [key]: value }));
    },
    []
  );

  const handleSave = useCallback(() => {
    onSave(settings);
  }, [onSave, settings]);

  return { settings, loading, update, handleSave };
}
