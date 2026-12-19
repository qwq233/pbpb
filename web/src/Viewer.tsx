import { useEffect, useRef, useState } from 'react'
import {
  Alert, Anchor, Box, Button, Center, Flex, Group, Loader, Paper, ScrollArea, Stack, Text,
  Typography, useComputedColorScheme,
} from '@mantine/core'
import { IconExternalLink } from '@tabler/icons-react'
import type { Player } from 'asciinema-player'

const [, first, second] = location.pathname.split('/')
const params = new URLSearchParams(location.search)
const preview = document.querySelector<HTMLTemplateElement>('#preview')

function Recording() {
  const ref = useRef<HTMLDivElement>(null)
  const [error, setError] = useState(false)
  useEffect(() => {
    const source = second ? '/' + second : 'data:application/json;base64,' + preview?.content.textContent
    let player: Player | undefined
    import('asciinema-player').then(p => {
      if (ref.current) player = p.create(source, ref.current)
    }).catch(() => setError(true))
    return () => player?.dispose()
  }, [])
  return error ? <Alert color="red">Unable to play this recording.</Alert> : <div ref={ref}/>
}

function Source() {
  const scheme = useComputedColorScheme('dark')
  const language = decodeURIComponent(second || 'plaintext').toLowerCase()
  const style = params.get('style')
  const theme = style && /^[\w-]+$/.test(style) ? style : scheme === 'dark' ? 'github-dark' : 'github'
  const [source, setSource] = useState<{ code: string; lines: number }>()
  const [error, setError] = useState(false)
  useEffect(() => {
    const controller = new AbortController()
    const request = fetch('/' + first, { signal: controller.signal, redirect: 'error' })
      .then(response => {
        if (!response.ok) throw Error('Paste unavailable')
        return response.text()
      })
    Promise.all([request, import('./languages')]).then(([text, { default: hljs }]) => {
      const code = hljs.highlight(text, { language }).value
      setSource({ code, lines: text.replace(/\n$/, '').split('\n').length })
    }).catch(() => { if (!controller.signal.aborted) setError(true) })
    return () => controller.abort()
  }, [language])
  useEffect(() => {
    if (source && /^#L-\d+$/.test(location.hash)) {
      document.getElementById(location.hash.slice(1))?.scrollIntoView()
    }
  }, [source])
  if (error) return <Alert color="red">Unable to load this paste.</Alert>
  if (!source) return <Center py="xl"><Loader/></Center>
  return <Paper withBorder p="md">
    <link rel="stylesheet" href={'/static/' + theme + '.css'}/>
    <ScrollArea type="auto" className="hljs">
      <Flex gap="lg" p="md" ff="monospace" fz="sm" lh={1.7}>
        <Box component="pre" m={0} ff="inherit">
          {Array.from({ length: source.lines }, (_, i) => {
            const id = 'L-' + (i + 1)
            return <Anchor id={id} key={id} href={'#' + id} display="block" ta="right" c="dimmed" inherit>{i + 1}</Anchor>
          })}
        </Box>
        <Box component="pre" m={0} ff="inherit" flex={1} miw={0} className="hljs"
          dangerouslySetInnerHTML={{ __html: source.code }}/>
      </Flex>
    </ScrollArea>
  </Paper>
}

export function Viewer() {
  const doc = first === 'r'
  const terminal = first === 't'
  const name = doc || terminal ? second : first
  const css = params.get('css')
  return <Stack>
    {css && /^[\w~-]+$/.test(css) && <link rel="stylesheet" href={'/' + css + '.css'}/>}
    <Group justify="space-between">
      <Text ff="monospace" fw={600}>{name ? decodeURIComponent(name) : 'Recording'}</Text>
      {name && <Button component="a" variant="default" href={'/' + name} rightSection={<IconExternalLink size={16}/>}>Raw</Button>}
    </Group>
    {terminal ? <Recording/> : doc
      ? <Paper withBorder p="xl"><Typography><div dangerouslySetInnerHTML={{ __html: preview?.innerHTML ?? '' }}/></Typography></Paper>
      : <Source/>}
  </Stack>
}
