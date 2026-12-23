/** Looks things up while the user types. Only the answer to the latest question counts, and none once it was stopped. */
export class Lookup {
  private waiting: symbol | null = null;

  /** `undefined` if the answer is not wanted any more. */
  async ask<T>(question: () => Promise<T>): Promise<T | undefined> {
    const own = Symbol();
    this.waiting = own;
    const answer = await question();
    if (this.waiting !== own) return undefined;
    this.waiting = null;
    return answer;
  }

  /** Returns whether there was something to stop. */
  stop(): boolean {
    const was = this.waiting !== null;
    this.waiting = null;
    return was;
  }
}
