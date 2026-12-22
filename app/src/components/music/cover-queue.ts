export type CoverPriority = 'high' | 'normal'

export class CoverRequestCancelledError extends Error {
  constructor() {
    super('Cover request cancelled')
    this.name = 'CoverRequestCancelledError'
  }
}

export function isCoverRequestCancelled(error: unknown): boolean {
  return error instanceof CoverRequestCancelledError
}

interface QueueTask {
  run: () => Promise<string>
  resolve: (value: string) => void
  reject: (reason: unknown) => void
  cancelled: boolean
  started: boolean
  settled: boolean
}

const MAX_CONCURRENT_COVERS = 5
let activeCount = 0
// High priority (player cover, header cover, bottom capsule) runs FIFO.
const highQueue: QueueTask[] = []
// Normal priority (list row thumbnails) runs LIFO so visible viewport wins after fast scroll.
const normalQueue: QueueTask[] = []

function removeFromQueue(queue: QueueTask[], task: QueueTask): boolean {
  const index = queue.indexOf(task)
  if (index === -1) return false
  queue.splice(index, 1)
  return true
}

function settleResolve(task: QueueTask, value: string) {
  if (task.settled) return
  task.settled = true
  task.resolve(value)
}

function settleReject(task: QueueTask, reason: unknown) {
  if (task.settled) return
  task.settled = true
  task.reject(reason)
}

function drainCoverQueue() {
  while (activeCount < MAX_CONCURRENT_COVERS) {
    const task = highQueue.shift() ?? normalQueue.pop()
    if (!task) break
    if (task.cancelled) {
      settleReject(task, new CoverRequestCancelledError())
      continue
    }
    task.started = true
    activeCount++
    task
      .run()
      .then(
        (value) => {
          if (task.cancelled) settleReject(task, new CoverRequestCancelledError())
          else settleResolve(task, value)
        },
        (reason) => {
          if (task.cancelled) settleReject(task, new CoverRequestCancelledError())
          else settleReject(task, reason)
        }
      )
      .finally(() => {
        activeCount = Math.max(0, activeCount - 1)
        drainCoverQueue()
      })
  }
}

export function enqueueCoverRequest(
  run: () => Promise<string>,
  priority: CoverPriority = 'normal'
): { promise: Promise<string>; cancel: () => void } {
  let task!: QueueTask
  const promise = new Promise<string>((resolve, reject) => {
    task = { run, resolve, reject, cancelled: false, started: false, settled: false }
  })
  if (priority === 'high') {
    highQueue.push(task)
  } else {
    normalQueue.push(task)
  }
  drainCoverQueue()
  return {
    promise,
    cancel: () => {
      if (task.cancelled) return
      task.cancelled = true
      if (!task.started) {
        if (!removeFromQueue(highQueue, task)) {
          removeFromQueue(normalQueue, task)
        }
      }
      settleReject(task, new CoverRequestCancelledError())
    }
  }
}
