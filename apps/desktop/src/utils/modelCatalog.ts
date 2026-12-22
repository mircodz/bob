import type { ModelInfo } from "../types/bob";

export function modelUnavailable(models: ModelInfo[], model?: string): boolean {
  return Boolean(model && !models.some((entry) => entry.id === model));
}

// Share concurrent cache reads. A manual refresh supersedes any older cache
// read, and leaving the tab invalidates both kinds of request.
export function createModelReader(
  load: (refresh: boolean) => Promise<ModelInfo[]>,
  publish: (models: ModelInfo[]) => void,
  onRefreshing: (refreshing: boolean) => void
) {
  let pending: Promise<void> | undefined;
  let refreshing = false;

  function read(refresh = false): Promise<void> {
    if (pending && (!refresh || refreshing)) return pending;
    refreshing = refresh;
    if (refresh) onRefreshing(true);
    const request: Promise<void> = load(refresh)
      // A transport error is not an empty catalog. Keep the last known list.
      .catch(() => undefined)
      .then((models) => {
        // A submit waiting for an old read also needs the newer result.
        if (pending !== request) return pending;
        if (models) publish(models);
      })
      .finally(() => {
        if (pending !== request) return;
        pending = undefined;
        if (refresh) onRefreshing(false);
      });
    pending = request;
    return request;
  }

  return {
    read,
    dispose() {
      pending = undefined;
    },
  };
}
