// Generated from protocol/schema/protocol.schema.json by `mise run protocol:generate`.
// Do not edit.

import type * as Protocol from './protocol';

export interface ValidationError {
  instancePath: string;
  message?: string;
}

export interface Validator<T> {
  (data: unknown): data is T;
  errors?: ValidationError[] | null;
}

export declare const BookmarkKind: Validator<Protocol.BookmarkKind>;
export declare const BookmarkNode: Validator<Protocol.BookmarkNode>;
export declare const BookmarkRoot: Validator<Protocol.BookmarkRoot>;
export declare const Capabilities: Validator<Protocol.Capabilities>;
export declare const ErrorCode: Validator<Protocol.ErrorCode>;
export declare const ExtensionMessage: Validator<Protocol.ExtensionMessage>;
export declare const ExtensionMeta: Validator<Protocol.ExtensionMeta>;
export declare const HubMessage: Validator<Protocol.HubMessage>;
export declare const RootRole: Validator<Protocol.RootRole>;
export declare const RootStorage: Validator<Protocol.RootStorage>;
export declare const TargetIdentity: Validator<Protocol.TargetIdentity>;
export declare const ToolErrorCode: Validator<Protocol.ToolErrorCode>;
export declare const UnlockDuration: Validator<Protocol.UnlockDuration>;
