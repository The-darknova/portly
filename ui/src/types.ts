export type Protocol = "tcp" | "udp";

export interface ListeningSocket {
  protocol: Protocol;
  local_address: string;
  local_port: number;
  pid: number | null;
  process_name: string | null;
  process_path: string | null;
  cwd: string | null;
  user: string | null;
  state: string;
  is_elevated: boolean;
}

export interface PortConflict {
  port: number;
  protocol: Protocol;
  sockets: ListeningSocket[];
  distinct_pids: number[];
  has_address_collision: boolean;
}

export interface KillRequest {
  pid: number;
  force: boolean;
  escalate: boolean;
}

export interface QuickActionRequest {
  port: number;
  protocol?: string;
  action: "browser" | "terminal" | "file_manager" | "editor";
  target_path?: string;
}

export type Theme = "dark" | "light";

export interface PortlyConfig {
  preferred_editor?: string | null;
  preferred_terminal?: string | null;
  auto_refresh_secs: number;
  use_https: boolean;
  pinned_ports: number[];
  theme: Theme;
}

export type CliLinkState =
  | "SystemManaged"
  | "Linked"
  | "LinkedNotInPath"
  | "NotLinked";

export interface CliLinkStatus {
  state: CliLinkState;
  cli_name: string;
  source_executable: string;
  link_path: string | null;
  active_on_path: string | null;
  in_path: boolean;
  can_uninstall: boolean;
  message: string;
}
