// localstorage, so the login page gets the theme too
const KEY = 'theme'

// one css file each in `themes`, color is its `page` value
export const THEMES = { butter: '#f3d679', sky: '#b5d0e8', stone: '#d2d7d4', pink: '#f7bfcd', night: '#1e2740' }
export type Name = keyof typeof THEMES

function saved(): Name {
  try {
    const name = localStorage.getItem(KEY)
    if (name && Object.hasOwn(THEMES, name)) return name as Name
  } catch {
    // storage blocked
  }
  return 'butter'
}

let name = $state(saved())
document.documentElement.dataset.theme = saved()

export const theme = {
  get name() {
    return name
  },
  choose(wanted: Name) {
    name = document.documentElement.dataset.theme = wanted
    try {
      localStorage.setItem(KEY, wanted)
    } catch {
      // only lasts until reload then
    }
  },
}
