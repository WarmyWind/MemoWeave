import type { GraphNode, MemoryGraph } from '../../bridge';
import {
  layoutGraph,
  type GraphLane,
  type GraphLayoutMode,
  type NodeBox,
} from './layout';

export interface GraphLayoutWorkerRequest {
  requestId: number;
  nodes: GraphNode[];
  edges: MemoryGraph['edges'];
  center?: string;
  mode: GraphLayoutMode;
  aspectRatio: number;
}

export interface GraphLayoutWorkerResponse {
  requestId: number;
  positions?: Array<[string, { x: number; y: number }]>;
  sizes?: Array<[string, NodeBox]>;
  width?: number;
  height?: number;
  lanes?: GraphLane[];
  error?: string;
}

interface WorkerScopeLike {
  addEventListener: (
    type: 'message',
    listener: (ev: MessageEvent<GraphLayoutWorkerRequest>) => void,
  ) => void;
  postMessage: (message: GraphLayoutWorkerResponse) => void;
}

const workerScope = globalThis as unknown as WorkerScopeLike;

workerScope.addEventListener('message', ev => {
  const req = ev.data;
  try {
    const result = layoutGraph(
      req.nodes,
      req.edges,
      req.center,
      req.mode,
      req.aspectRatio,
    );
    workerScope.postMessage({
      requestId: req.requestId,
      positions: [...result.positions.entries()],
      sizes: [...result.sizes.entries()],
      width: result.width,
      height: result.height,
      lanes: result.lanes,
    });
  } catch (err) {
    workerScope.postMessage({
      requestId: req.requestId,
      error: err instanceof Error ? err.message : '图谱布局计算失败',
    });
  }
});
