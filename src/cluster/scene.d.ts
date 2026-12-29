import type { Dispatch, GraphData } from './model';
export interface SceneActions {
  textureWorker?: () => Worker;
  dispatch: Dispatch;
  gateway(ids: string[]): void;
  save(layout: unknown): void;
  blocked(): boolean;
}
export function mountScene(
  root: ShadowRoot,
  data: GraphData,
  layout: unknown,
  actions: SceneActions,
): {
  update(data: GraphData): void;
  dispose(): void;
};
