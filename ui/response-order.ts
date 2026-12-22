/**
 * Keeps replies for one piece of state in order, so the reply of an older
 * request cannot replace what a newer one has already shown.
 *
 * Call `begin()` when a read starts and `accept(token)` when it returns.
 * After a change completes, its reply describes the newest state, so call
 * `acceptCompleted()`: reads that started earlier are then ignored.
 */
export class ResponseOrder {
  private issued = 0;
  private applied = 0;

  begin(): number {
    return ++this.issued;
  }

  accept(token: number): boolean {
    if (token <= this.applied) return false;
    this.applied = token;
    return true;
  }

  acceptCompleted(): void {
    this.applied = this.begin();
  }
}
