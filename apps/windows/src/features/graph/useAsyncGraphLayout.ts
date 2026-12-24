import { useEffect, useMemo, useRef, useState } from 'react';
import type { GraphNode, MemoryGraph } from '../../bridge';
import { buildGraphLayoutSignature } from './graphPerf';
import type {
  GraphLayoutWorkerRequest,
  GraphLayoutWorkerResponse,
} from './graphLayout.worker';
import { layoutGraph, type GraphLayout, type GraphLayoutMode } from './layout';

export const ASYNC_LAYOUT_NODE_THRESHOLD = 60;

const EMPTY_LAYOUT: GraphLayout = {
  positions: new Map(),
  sizes: new Map(),
  width: 1100,
  height: 720,
};

export function useAsyncGraphLayout(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  center: string | undefined,
  layoutMode: GraphLayoutMode,
  canvasAspect: number,
): { layout: GraphLayout; computing: boolean } {
  const signature = useMemo(
    () => buildGraphLayoutSignature(layoutMode, canvasAspect, center, nodes, edges),
    [layoutMode, canvasAspect, center, nodes, edges],
  );
  const useWorker = nodes.length > ASYNC_LAYOUT_NODE_THRESHOLD && typeof Worker !== 'undefined';

  const syncLayout = useMemo(() => {
    if (useWorker) return null;
    return layoutGraph(nodes, edges, center, layoutMode, canvasAspect);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signature, useWorker]);

  const [asyncState, setAsyncState] = useState<{ sig: string; layout: GraphLayout }>(() => ({
    sig: '',
    layout: EMPTY_LAYOUT,
  }));
  const workerRef = useRef<Worker | null>(null);
  const seqRef = useRef(0);

  useEffect(() => () => {
    workerRef.current?.terminate();
    workerRef.current = null;
  }, []);

  useEffect(() => {
    if (!useWorker) return;
    const reqId = ++seqRef.current;
    const targetSig = signature;
    try {
      if (!workerRef.current) {
        workerRef.current = new Worker(
          new URL('./graphLayout.worker.ts', import.meta.url),
          { type: 'module' },
        );
      }
      const worker = workerRef.current;
      const onMessage = (ev: MessageEvent<GraphLayoutWorkerResponse>) => {
        const msg = ev.data;
        if (!msg || msg.requestId !== seqRef.current) return;
        if (msg.error || !msg.positions || !msg.sizes) {
          const fallback = layoutGraph(nodes, edges, center, layoutMode, canvasAspect);
          setAsyncState({ sig: targetSig, layout: fallback });
          return;
        }
        setAsyncState({
          sig: targetSig,
          layout: {
            positions: new Map(msg.positions),
            sizes: new Map(msg.sizes),
            width: msg.width ?? 1100,
            height: msg.height ?? 720,
            lanes: msg.lanes,
          },
        });
      };
      const onError = () => {
        if (reqId !== seqRef.current) return;
        const fallback = layoutGraph(nodes, edges, center, layoutMode, canvasAspect);
        setAsyncState({ sig: targetSig, layout: fallback });
      };
      worker.addEventListener('message', onMessage);
      worker.addEventListener('error', onError);
      const payload: GraphLayoutWorkerRequest = {
        requestId: reqId,
        nodes: [...nodes],
        edges,
        center,
        mode: layoutMode,
        aspectRatio: canvasAspect,
      };
      worker.postMessage(payload);
      return () => {
        worker.removeEventListener('message', onMessage);
        worker.removeEventListener('error', onError);
      };
    } catch {
      const fallback = layoutGraph(nodes, edges, center, layoutMode, canvasAspect);
      setAsyncState({ sig: targetSig, layout: fallback });
      return undefined;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signature, useWorker]);

  if (!useWorker) {
    return { layout: syncLayout ?? EMPTY_LAYOUT, computing: false };
  }
  return {
    layout: asyncState.layout,
    computing: asyncState.sig !== signature,
  };
}
