import { useEffect, useMemo, useRef, useState } from 'react';
import { simulateWorkspace } from '../lib/api';
import { renderPreviewHtml } from '../lib/preview-render';
import type { SimulateResult, WorkspaceDocument } from '../lib/types';

interface UsePreviewSimulationOptions {
  doc: WorkspaceDocument;
  greetingIndex: number;
  userName?: string;
  variables?: Record<string, string>;
  toggles?: Record<string, string>;
  debounceMs?: number;
  enabled?: boolean;
}

export function usePreviewSimulation({
  doc,
  greetingIndex,
  userName,
  variables,
  toggles,
  debounceMs = 250,
  enabled = true,
}: UsePreviewSimulationOptions) {
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);
  const [simError, setSimError] = useState<string | null>(null);
  const docRef = useRef(doc);
  docRef.current = doc;
  const hasRunRef = useRef(false);

  const safeIndex = greetingIndex >= 0 && greetingIndex < doc.greetings.length ? greetingIndex : -1;

  const previewSource = useMemo(() => {
    if (safeIndex >= 0 && doc.greetings[safeIndex]) {
      return doc.greetings[safeIndex].content;
    }
    return doc.first_message || doc.description;
  }, [doc.greetings, doc.first_message, doc.description, safeIndex]);

  const workspaceDir = doc.workspace_dir;
  const manifest = doc.manifest;
  const description = doc.description;
  const firstMessage = doc.first_message;
  const lorebook = doc.lorebook;
  const luaTriggers = doc.lua_triggers;
  const triggerScripts = doc.trigger_scripts;
  const prompts = doc.prompts;
  const regexScripts = doc.regex_scripts;
  const docVariables = doc.variables;
  const docToggles = doc.toggles;

  const resetKey = `${workspaceDir}\0${safeIndex}`;
  const lastResetKeyRef = useRef(resetKey);
  useEffect(() => {
    if (lastResetKeyRef.current === resetKey) return;
    lastResetKeyRef.current = resetKey;
    setSimResult(null);
    setSimError(null);
    hasRunRef.current = false;
  }, [resetKey]);

  const simDoc = useMemo<WorkspaceDocument>(() => {
    const cur = docRef.current;
    if (
      cur.workspace_dir === workspaceDir &&
      cur.manifest === manifest &&
      cur.description === description &&
      cur.first_message === firstMessage &&
      cur.lorebook === lorebook &&
      cur.lua_triggers === luaTriggers &&
      cur.trigger_scripts === triggerScripts &&
      cur.prompts === prompts &&
      cur.regex_scripts === regexScripts &&
      cur.variables === docVariables &&
      cur.toggles === docToggles
    ) {
      return cur;
    }
    return {
      ...cur,
      workspace_dir: workspaceDir,
      manifest,
      description,
      first_message: firstMessage,
      lorebook,
      lua_triggers: luaTriggers,
      trigger_scripts: triggerScripts,
      prompts,
      regex_scripts: regexScripts,
      variables: docVariables,
      toggles: docToggles,
    };
  }, [
    workspaceDir,
    manifest,
    description,
    firstMessage,
    lorebook,
    luaTriggers,
    triggerScripts,
    prompts,
    regexScripts,
    docVariables,
    docToggles,
  ]);

  useEffect(() => {
    if (!enabled) {
      hasRunRef.current = false;
      return;
    }
    let cancelled = false;
    const run = () => {
      void simulateWorkspace(
        simDoc.workspace_dir,
        {
          message: '',
          mode: 'editdisplay',
          greeting_index: safeIndex,
          ...(userName !== undefined ? { user_name: userName.trim() || 'User' } : {}),
          ...(variables ? { variables } : {}),
          ...(toggles ? { toggles } : {}),
          input_text: previewSource,
        },
        simDoc,
      )
        .then((res) => {
          if (!cancelled) {
            setSimResult(res);
            setSimError(res.lua_error ?? null);
          }
        })
        .catch((err) => {
          if (!cancelled) {
            setSimError(err instanceof Error ? err.message : String(err));
          }
        });
    };

    if (!hasRunRef.current) {
      hasRunRef.current = true;
      run();
      return () => {
        cancelled = true;
      };
    }

    const timer = window.setTimeout(run, debounceMs);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [enabled, simDoc, safeIndex, previewSource, userName, variables, toggles, debounceMs]);

  const rendered = useMemo(() => {
    if (!enabled) return { html: '', rawCss: '' };
    const text = simResult ? simResult.after_regex : previewSource;
    return renderPreviewHtml(text, doc.background_html, doc.workspace_dir, doc.assets);
  }, [enabled, simResult, previewSource, doc.background_html, doc.workspace_dir, doc.assets]);

  return { safeIndex, previewSource, simResult, simError, rendered };
}
