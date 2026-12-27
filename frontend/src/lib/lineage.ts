import type { ColumnRef, Lineage } from '../api/catalog'

export interface LineageStep extends ColumnRef {
  /** What was done between this column and the one nearer the start. */
  operation: string
  /** How many steps away it is. */
  distance: number
}

const key = (c: ColumnRef) => JSON.stringify([c.table_id, c.column_name])

/** Every column that `start` comes from, or that comes from it, nearest first. */
export function follow(edges: Lineage['edges'], start: ColumnRef, direction: 'upstream' | 'downstream'): LineageStep[] {
  const [from, to] = direction === 'upstream' ? (['target', 'source'] as const) : (['source', 'target'] as const)
  const seen = new Set([key(start)])
  const steps: LineageStep[] = []
  let near: ColumnRef[] = [start]
  for (let distance = 1; near.length; distance++) {
    const next: LineageStep[] = []
    for (const column of near) {
      for (const edge of edges) {
        if (key(edge[from]) !== key(column) || seen.has(key(edge[to]))) continue
        seen.add(key(edge[to]))
        next.push({ ...edge[to], operation: edge.operation, distance })
      }
    }
    steps.push(...next)
    near = next
  }
  return steps
}
