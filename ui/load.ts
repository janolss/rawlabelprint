/**
 * Runs independent loaders at the same time. A slow loader does not hold back
 * the others, and a failing one is reported without stopping the rest.
 */
export async function loadIndependently(
  loaders: Record<string, () => Promise<void>>,
  onError: (name: string, error: unknown) => void
): Promise<void> {
  await Promise.all(
    Object.entries(loaders).map(async ([name, load]) => {
      try {
        await load();
      } catch (e) {
        onError(name, e);
      }
    })
  );
}
