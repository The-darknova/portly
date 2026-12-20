export type Protocol = "tcp" | "udp";

export type QuickFilter = "all" | "web" | "tcp" | "udp" | "conflicts";

export const WEB_PORTS: ReadonlySet<number> = new Set([
  80, 443, 3000, 3001, 3002, 3003, 4000, 4173, 4200, 4321, 5000, 5001, 5173, 5174, 6006, 8000,
  8008, 8080, 8081, 8443, 8888, 9000,
]);

export function isWebPort(port: number): boolean {
  return WEB_PORTS.has(port);
}

export interface ProcessAncestor {
  pid: number;
  name: string;
}

export type ContainerRuntime = "docker" | "podman";

export interface ContainerInfo {
  runtime: ContainerRuntime;
  id: string;
  name: string;
  image?: string | null;
  container_port?: number | null;
}

export interface ListeningSocket {
  protocol: Protocol;
  local_address: string;
  local_port: number;
  pid: number | null;
  pids?: number[];
  process_name: string | null;
  process_path: string | null;
  cwd: string | null;
  user: string | null;
  state: string;
  is_elevated: boolean;
  parent_pid: number | null;
  process_tree: ProcessAncestor[];
  memory_bytes: number | null;
  cpu_usage: number | null;
  container?: ContainerInfo | null;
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
  pids?: number[];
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
