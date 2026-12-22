import { inject, onBeforeUnmount, ref } from 'vue'

/**
 * Move and resize a canvas node with the mouse. Nodes sit inside the scaled canvas, so
 * mouse distances are divided by the zoom to get canvas distances.
 */
export function useNodeDrag({ getPosition, minWidth, minHeight, onChange }) {
  const canvasZoom = inject('canvasZoom', () => 1)
  const isDragging = ref(false)
  const isResizing = ref(false)
  let stop = null

  function track(e, active, applyDelta) {
    stop?.()
    const { clientX, clientY } = e
    const start = { ...getPosition() }

    e.preventDefault()
    e.stopPropagation()

    function onMove(moveEvent) {
      const zoom = canvasZoom()
      onChange({
        ...start,
        ...applyDelta(start, (moveEvent.clientX - clientX) / zoom, (moveEvent.clientY - clientY) / zoom)
      })
    }

    stop = () => {
      active.value = false
      document.removeEventListener('mousemove', onMove)
      document.removeEventListener('mouseup', stop)
      document.body.classList.remove('tile-dragging')
      stop = null
    }

    active.value = true
    document.addEventListener('mousemove', onMove)
    document.addEventListener('mouseup', stop)
  }

  function startDrag(e) {
    track(e, isDragging, (start, deltaX, deltaY) => ({ x: start.x + deltaX, y: start.y + deltaY }))
    document.body.classList.add('tile-dragging')
  }

  function startResize(e) {
    track(e, isResizing, (start, deltaX, deltaY) => ({
      width: Math.max(minWidth, (start.width || minWidth) + deltaX),
      height: Math.max(minHeight, (start.height || minHeight) + deltaY)
    }))
  }

  // The node can go away mid-drag, e.g. when a canvas reload replaces it.
  onBeforeUnmount(() => stop?.())

  return { isDragging, isResizing, startDrag, startResize }
}
