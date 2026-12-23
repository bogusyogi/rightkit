// Port factories for `useProviderKeys` and `useVocabulary` over a host's commands. The command names are
// configuration; the argument shapes are fixed here. Imports only types.
import type { CommandInvoke } from "./command-backend.js";
import type { ProviderKeyCheck, ProviderKeysPort } from "./provider-keys.js";
import type { VocabularyPort, VocabularySuggestionLike, VocabularyTerm } from "./vocabulary.js";

export interface ProviderKeysCommands {
  invoke: CommandInvoke;
  /** Resolves which keys are saved. */
  statusCommand: string;
  /** Takes `{ provider, key }`. */
  validateCommand: string;
  /** Takes `{ update }` and resolves the new status. */
  updateCommand: string;
  /** The `update` field that stores a key. Default `<provider>_key`. */
  keyField?: (provider: string) => string;
  /** The `update` field that removes a key. Default `clear_<provider>`. */
  clearField?: (provider: string) => string;
}

export function createProviderKeysPort<P extends string, S>(commands: ProviderKeysCommands): ProviderKeysPort<P, S> {
  const { invoke, statusCommand, validateCommand, updateCommand } = commands;
  const keyField = commands.keyField ?? ((provider: string) => `${provider}_key`);
  const clearField = commands.clearField ?? ((provider: string) => `clear_${provider}`);
  return {
    status: () => invoke<S>(statusCommand),
    validate: (provider, key) => invoke<ProviderKeyCheck>(validateCommand, { provider, key }),
    save: (provider, key) => invoke<S>(updateCommand, { update: { [keyField(provider)]: key } }),
    clear: (provider) => invoke<S>(updateCommand, { update: { [clearField(provider)]: true } }),
  };
}

export interface VocabularyCommandNames {
  list: string;
  listSuggestions: string;
  /** Takes `{ term, soundsLike }`. */
  add: string;
  /** Takes `{ terms }`. */
  importTerms: string;
  /** Takes `{ id }`. */
  remove: string;
  /** Takes `{ term }`. */
  acceptSuggestion: string;
  /** Takes `{ term }`. */
  dismissSuggestion: string;
}

export function createVocabularyPort<E extends VocabularyTerm, S extends VocabularySuggestionLike>(
  invoke: CommandInvoke,
  names: VocabularyCommandNames,
): VocabularyPort<E, S> {
  return {
    list: () => invoke<E[]>(names.list),
    listSuggestions: () => invoke<S[]>(names.listSuggestions),
    add: (term, soundsLike) => invoke<E>(names.add, { term, soundsLike }),
    importTerms: (terms) => invoke<E[]>(names.importTerms, { terms }),
    remove: (id) => invoke<boolean>(names.remove, { id }),
    acceptSuggestion: (term) => invoke<E | null>(names.acceptSuggestion, { term }),
    dismissSuggestion: (term) => invoke<void>(names.dismissSuggestion, { term }),
  };
}
