// Generated from protocol/schema/protocol.schema.json by `mise run protocol:generate`.
// Do not edit.

export type BookmarkKind = "bookmark" | "folder" | "separator";
export type RootRole = "bar" | "other" | "menu" | "mobile";
export type ErrorCode =
  | ("unsupported_version" | "repair_needed" | "auth_failed" | "invalid_message" | "timeout")
  | "pairing_unavailable"
  | "pairing_failed"
  | "pairing_rejected";
/**
 * Messages the extension sends. The hub tolerates unknown fields here so a
 * newer extension can add optional fields without a version bump.
 *
 * Nonces, public keys, and signatures are base64url without padding.
 */
export type ExtensionMessage =
  | {
      extNonce: string;
      instanceId: string;
      meta: ExtensionMeta;
      protocolVersion: number;
      type: "hello";
    }
  | {
      extSig: string;
      type: "auth";
    }
  | {
      alias?: string | null;
      extCommit: string;
      extPublicKey: string;
      machine: string;
      meta: ExtensionMeta;
      profile: string;
      protocolVersion: number;
      type: "pair_hello";
    }
  | {
      extMac: string;
      extNonce: string;
      type: "pair_confirm";
    }
  | {
      type: "ping";
    };
/**
 * Messages the hub sends. The extension rejects unknown fields.
 */
export type HubMessage =
  | {
      hubId: string;
      hubNonce: string;
      hubSig: string;
      hubVersion: string;
      protocolVersion: number;
      type: "hello_ack";
    }
  | {
      targetKey: string;
      type: "ready";
    }
  | {
      hubId: string;
      hubMac: string;
      hubNonce: string;
      hubPublicKey: string;
      protocolVersion: number;
      type: "pair_hello_ack";
    }
  | {
      targetKey: string;
      type: "pair_complete";
    }
  | {
      type: "pong";
    }
  | {
      code: ErrorCode;
      message: string;
      type: "error";
    };
export type UnlockDuration = "1m" | "5m" | "10m" | "30m" | "1h";

export interface BookmarkNode {
  childCount?: number | null;
  children?: BookmarkNode[] | null;
  dateAdded?: string | null;
  id: string;
  index: number;
  kind: BookmarkKind;
  parentId?: string | null;
  path: string;
  role?: RootRole | null;
  title: string;
  url?: string | null;
}
/**
 * Self-reported and informational only; never grants access.
 */
export interface ExtensionMeta {
  browser: string;
  browserVersion?: string | null;
  extensionVersion: string;
  os?: string | null;
  profileLabel?: string | null;
}
export interface TargetIdentity {
  aliases?: string[];
  browser: string;
  capabilities?: string[];
  displayName: string;
  instanceId: string;
  machine: string;
  profile: string;
  slug: string;
}
