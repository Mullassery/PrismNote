import { describe, expect, it } from 'vitest'
import { follow } from '../lib/lineage'

const c = (table_id: string, column_name: string) => ({ table_id, column_name })
const edges = [
  { source: c('raw', 'a'), target: c('clean', 'a'), operation: 'filter' },
  { source: c('clean', 'a'), target: c('out', 'total'), operation: 'sum' },
  // a cell that overwrites its own table
  { source: c('out', 'total'), target: c('clean', 'a'), operation: 'merge' },
]

describe('follow', () => {
  it('goes all the way up, nearest first, and stops at loops', () => {
    const steps = follow(edges, c('out', 'total'), 'upstream')
    expect(steps.map((s) => [s.table_id, s.operation, s.distance])).toEqual([
      ['clean', 'sum', 1],
      ['raw', 'filter', 2],
    ])
  })

  it('goes down', () => {
    expect(follow(edges, c('raw', 'a'), 'downstream').map((s) => s.table_id)).toEqual(['clean', 'out'])
    expect(follow(edges, c('other', 'a'), 'downstream')).toEqual([])
  })
})
