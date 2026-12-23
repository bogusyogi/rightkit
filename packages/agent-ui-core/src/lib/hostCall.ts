/** Runs a host command and rethrows its failure as an Error, whatever shape the host sent. */
export async function hostCall<T>(call: () => Promise<T>): Promise<T> {
  try {
    return await call();
  } catch (error: unknown) {
    if (error instanceof Error) throw error;
    if (typeof error === "object" && error !== null && "message" in error) {
      throw new Error(String(error.message));
    }
    throw new Error(String(error));
  }
}
