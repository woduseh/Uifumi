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
}

export function usePreviewSimulation({
  doc,
  greetingIndex,
  userName,
  variables,
  toggles,
  debounceMs = 250,
}: UsePreviewSimulationOptions) {
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);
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
  const charName = doc.manifest.name;
  const regexScripts = doc.regex_scripts;
  const docVariables = doc.variables;
  const docToggles = doc.toggles;

  const simDoc = useMemo<WorkspaceDocument>(
    () => ({
      ...docRef.current,
      workspace_dir: workspaceDir,
      manifest: { ...docRef.current.manifest, name: charName },
      regex_scripts: regexScripts,
      variables: docVariables,
      toggles: docToggles,
    }),
    [workspaceDir, charName, regexScripts, docVariables, docToggles],
  );

  useEffect(() => {
    let cancelled = false;
    const run = () => {
      void simulateWorkspace(
        simDoc.workspace_dir,
        {
          message: '',
          mode: 'editdisplay',
          ...(userName !== undefined ? { user_name: userName.trim() || 'User' } : {}),
          ...(variables ? { variables } : {}),
          ...(toggles ? { toggles } : {}),
          input_text: previewSource,
        },
        simDoc,
      )
        .then((res) => {
          if (!cancelled) setSimResult(res);
        })
        .catch(() => {});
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
  }, [simDoc, previewSource, userName, variables, toggles, debounceMs]);

  const rendered = useMemo(() => {
    const text = simResult ? simResult.after_regex : previewSource;
    return renderPreviewHtml(text, doc.background_html, doc.workspace_dir, doc.assets);
  }, [simResult, previewSource, doc.background_html, doc.workspace_dir, doc.assets]);

  return { safeIndex, previewSource, simResult, rendered };
}
