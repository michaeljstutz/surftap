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

export declare const Access: Validator<Protocol.Access>;
export declare const BackupArgs: Validator<Protocol.BackupArgs>;
export declare const BackupData: Validator<Protocol.BackupData>;
export declare const BackupResult: Validator<Protocol.BackupResult>;
export declare const BatchArgs: Validator<Protocol.BatchArgs>;
export declare const BatchError: Validator<Protocol.BatchError>;
export declare const BatchOp: Validator<Protocol.BatchOp>;
export declare const BatchOpKind: Validator<Protocol.BatchOpKind>;
export declare const BatchOutcome: Validator<Protocol.BatchOutcome>;
export declare const BatchResult: Validator<Protocol.BatchResult>;
export declare const BatchStatus: Validator<Protocol.BatchStatus>;
export declare const BookmarkKind: Validator<Protocol.BookmarkKind>;
export declare const BookmarkNode: Validator<Protocol.BookmarkNode>;
export declare const BookmarkRoot: Validator<Protocol.BookmarkRoot>;
export declare const Capabilities: Validator<Protocol.Capabilities>;
export declare const Capability: Validator<Protocol.Capability>;
export declare const CapabilitySetting: Validator<Protocol.CapabilitySetting>;
export declare const CapabilitySettings: Validator<Protocol.CapabilitySettings>;
export declare const CreateArgs: Validator<Protocol.CreateArgs>;
export declare const DeleteArgs: Validator<Protocol.DeleteArgs>;
export declare const DuplicateGroup: Validator<Protocol.DuplicateGroup>;
export declare const ErrorCode: Validator<Protocol.ErrorCode>;
export declare const ExtensionMessage: Validator<Protocol.ExtensionMessage>;
export declare const ExtensionMeta: Validator<Protocol.ExtensionMeta>;
export declare const FolderLimits: Validator<Protocol.FolderLimits>;
export declare const GetArgs: Validator<Protocol.GetArgs>;
export declare const GetChildrenArgs: Validator<Protocol.GetChildrenArgs>;
export declare const GetTreeArgs: Validator<Protocol.GetTreeArgs>;
export declare const HubMessage: Validator<Protocol.HubMessage>;
export declare const MoveArgs: Validator<Protocol.MoveArgs>;
export declare const MutationResult: Validator<Protocol.MutationResult>;
export declare const NodesResult: Validator<Protocol.NodesResult>;
export declare const Pause: Validator<Protocol.Pause>;
export declare const PolicyConfig: Validator<Protocol.PolicyConfig>;
export declare const RootOverride: Validator<Protocol.RootOverride>;
export declare const RootRole: Validator<Protocol.RootRole>;
export declare const RootStorage: Validator<Protocol.RootStorage>;
export declare const SearchArgs: Validator<Protocol.SearchArgs>;
export declare const SearchResult: Validator<Protocol.SearchResult>;
export declare const TargetIdentity: Validator<Protocol.TargetIdentity>;
export declare const ToolErrorCode: Validator<Protocol.ToolErrorCode>;
export declare const Unlock: Validator<Protocol.Unlock>;
export declare const UnlockDuration: Validator<Protocol.UnlockDuration>;
export declare const UpdateArgs: Validator<Protocol.UpdateArgs>;
