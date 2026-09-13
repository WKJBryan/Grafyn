export const CARD_SIZES = {
  prompt: { width: 200, height: 120 },
  llm: { width: 280, height: 200 },
  debate: { width: 280, height: 200 }
}

export function cardBounds(position = {}, kind = 'llm') {
  const defaults = CARD_SIZES[kind]
  return {
    x: Number.isFinite(position.x) ? position.x : 0,
    y: Number.isFinite(position.y) ? position.y : 0,
    width: Math.max(defaults.width, Number(position.width) || defaults.width),
    height: Math.max(defaults.height, Number(position.height) || defaults.height)
  }
}

export function overlaps(a, b, gap = 40) {
  return a.x < b.x + b.width + gap && a.x + a.width + gap > b.x &&
    a.y < b.y + b.height + gap && a.y + a.height + gap > b.y
}

// Place only the incoming card. Existing user positions remain untouched.
export function findFreePosition(candidate, occupied, gap = 40) {
  const result = { ...candidate }
  let hit = occupied.find(bounds => overlaps(result, bounds, gap))
  while (hit) {
    result.y = hit.y + hit.height + gap
    hit = occupied.find(bounds => overlaps(result, bounds, gap))
  }
  return result
}

export function canvasBounds(tiles, debates = []) {
  return [
    ...tiles.flatMap(tile => [
      { id: `prompt:${tile.id}`, ...cardBounds(tile.position, 'prompt') },
      ...Object.entries(tile.responses || {}).map(([modelId, response]) => ({
        id: `llm:${tile.id}:${modelId}`, ...cardBounds(response.position)
      }))
    ]),
    ...debates.map(debate => ({ id: `debate:${debate.id}`, ...cardBounds(debate.position, 'debate') }))
  ]
}

export function fitViewport(bounds, width, height, maximumZoom = 1) {
  if (!bounds.length) return { x: 0, y: 0, zoom: 1 }
  const left = Math.min(...bounds.map(p => p.x))
  const top = Math.min(...bounds.map(p => p.y))
  const right = Math.max(...bounds.map(p => p.x + p.width))
  const bottom = Math.max(...bounds.map(p => p.y + p.height))
  const zoom = Math.max(0.005, Math.min(maximumZoom, (width - 80) / (right - left), (height - 80) / (bottom - top)))
  return { x: width / 2 - (left + right) * zoom / 2, y: height / 2 - (top + bottom) * zoom / 2, zoom }
}

export function arrangeCanvas(tiles, debates = []) {
  const positions = {}
  const occupied = []
  const seen = new Set()
  function place(id, position, kind) {
    const bounds = findFreePosition(cardBounds(position, kind), occupied, 80)
    positions[id] = bounds
    occupied.push(bounds)
    return bounds
  }
  function visit(tile, x, y) {
    if (seen.has(tile.id)) return
    seen.add(tile.id)
    const prompt = place(`prompt:${tile.id}`, { ...tile.position, x, y }, 'prompt')
    let nextY = prompt.y
    for (const [modelId, response] of Object.entries(tile.responses || {})) {
      const llm = place(`llm:${tile.id}:${modelId}`, { ...response.position, x: prompt.x + prompt.width + 100, y: nextY }, 'llm')
      for (const child of tiles.filter(t => t.parent_tile_id === tile.id && t.parent_model_id === modelId)) {
        visit(child, llm.x + llm.width + 100, llm.y)
      }
      nextY = llm.y + llm.height + 100
    }
  }
  for (const tile of [...tiles.filter(t => !t.parent_tile_id), ...tiles]) {
    if (!seen.has(tile.id)) visit(tile, 50, occupied.length ? Math.max(...occupied.map(p => p.y + p.height)) + 100 : 50)
  }
  for (const debate of debates) {
    place(`debate:${debate.id}`, { ...debate.position, x: occupied.length ? Math.max(...occupied.map(p => p.x + p.width)) + 100 : 50, y: 50 }, 'debate')
  }
  return positions
}
