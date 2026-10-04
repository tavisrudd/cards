"""Observable read-only source, version, transport and FUSE handle contracts."""
import asyncio
import errno
import json
import os
from pathlib import Path
import socket
import sys
import tempfile
from types import SimpleNamespace
import unittest
import subprocess

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
from card_fs import CardFilesystem
from card_fs_fuse import operations
from card_fs_socket import ProviderConnection, launch_viewer, await_initial_resource
from unittest.mock import patch


class FilesystemTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / 'AGENTS.md').write_text('fixture')
        self.card = self.root / 'notes/C149/index.org'
        self.card.parent.mkdir(parents=True)
        self.card.write_text('* COMMENT meta\n:PROPERTIES:\n:CARD_ID: C149\n:LANE: main\n:TODO_STATE: WAITING\n:ID: org:meta\n:ADDED: [2026-10-04 Sun]\n:END:\n#+title: C149 — Fixture\n* Context\n:PROPERTIES:\n:ID: org:context\n:ADDED: [2026-10-04 Sun]\n:END:\nOld text\n')
        self.backend = CardFilesystem(self.root)

    def test_alias_revision_and_retained_snapshot(self):
        old = self.backend.read('cards:C149')
        explicit = self.backend.read('cards:C149/index.org')
        self.assertEqual(old['canonical_uri'], explicit['canonical_uri'])
        self.assertEqual(self.backend.read('cards:notes/C149/index.org')['canonical_uri'], explicit['canonical_uri'])
        self.assertEqual(self.backend.read('cards:files/notes/C149/index.org')['canonical_uri'], explicit['canonical_uri'])
        self.assertEqual(old['revision'], explicit['revision'])
        self.assertEqual(old['origin']['path'], str(self.card))
        self.card.write_text(self.card.read_text().replace('Old', 'New'))
        changes = self.backend.changes()
        self.assertEqual({change['uri'] for change in changes}, {'cards:C149/index.org'})
        self.assertIn('Old text', self.backend.read('cards:C149/index.org', old['revision'])['text'])
        self.assertIn('New text', self.backend.read('cards:C149')['text'])

    def test_status_membership_and_no_generated_origin(self):
        before = self.backend.read('cards:waiting/')
        self.assertNotIn('origin', before)
        self.assertIn('cards:C149/index.org', before['text'])
        self.card.write_text(self.card.read_text().replace('WAITING', 'DONE'))
        self.assertIn('cards:waiting/', {entry['uri'] for entry in self.backend.changes()})
        self.assertEqual(self.backend.entries('cards:waiting/'), [])

    def test_paths_links_and_symlink_escape(self):
        for uri in ('cards:../C149', 'cards:C149/%2e%2e/secret', 'cards:C149//index.org', 'cards:main/C149'):
            with self.assertRaises((ValueError, FileNotFoundError)):
                self.backend.read(uri)
        secret = self.root / 'secret'
        secret.write_text('private')
        (self.card.parent / 'escape').symlink_to(secret)
        with self.assertRaises(OSError):
            self.backend.read('cards:C149/escape')
        self.assertEqual(self.backend.resolve('cards:C149', '../C149/index.org')['uri'], 'cards:C149/index.org')
        docs = self.root / 'docs/context.org'
        docs.parent.mkdir()
        docs.write_text('* Doc')
        self.assertEqual(self.backend.resolve('cards:C149', '../../docs/context.org')['uri'], 'file:' + str(docs))
        self.assertEqual(self.backend.resolve('cards:C149', 'id:org:context')['target'], {'id': 'org:context'})
        docs.write_text('* Doc\n:PROPERTIES:\n:ID: org:documentation\n:END:\n')
        self.assertEqual(self.backend.resolve('cards:C149', 'id:org:documentation')['uri'], 'file:' + str(docs))
        report = self.card.parent / 'report--review.org'
        report.write_text('* Finding\n:PROPERTIES:\n:ID: org:finding\n:END:\n')
        self.assertEqual(self.backend.resolve('cards:C149', 'id:org:finding')['uri'], 'cards:C149/report--review.org')

    def test_json_rpc_read_and_mutation_rejection(self):
        controller, viewer = socket.socketpair()
        self.addCleanup(controller.close)
        self.addCleanup(viewer.close)
        connection = ProviderConnection(controller, self.backend)
        connection.handle(dict(jsonrpc='2.0', id='ov:1', method='fs.read',
                               params=dict(provider='cards', uri='cards:C149')))
        reply = json.loads(connection.outgoing)
        self.assertEqual(reply['result']['canonical_uri'], 'cards:C149/index.org')
        connection.outgoing.clear()
        connection.handle(dict(jsonrpc='2.0', id='ov:2', method='fs.write', params=dict(provider='cards')))
        self.assertEqual(json.loads(connection.outgoing)['error']['code'], -32601)

    def test_directory_alias_mime_and_watch_bounds(self):
        self.assertTrue(self.backend.canonical('cards:C149/').endswith('/'))
        self.assertIn('cards:C149/index.org', self.backend.entries('cards:C149/'))
        self.assertEqual(self.backend.entries('cards:notes/C149/'), self.backend.entries('cards:C149/'))
        self.assertEqual(self.backend.entries('cards:files/notes/C149/'), self.backend.entries('cards:C149/'))
        readme = self.root / 'README.md'
        readme.write_text('# Readme')
        markdown = self.backend.read('cards:files/README.md', watch=False)
        self.assertNotIn('mime', markdown)
        self.assertEqual(markdown['canonical_uri'], 'cards:files/README.md')
        self.assertEqual(self.backend.watched, {})
        with patch('card_fs.MAX_WATCHES', 1):
            self.backend.read('cards:C149')
            with self.assertRaisesRegex(ValueError, 'watch limit'):
                self.backend.read('cards:waiting/')
            self.assertEqual(self.backend.resolve('cards:C149', 'id:org:context')['uri'], 'cards:C149/index.org')

    def test_raw_rust_source_uses_viewer_filename_rules(self):
        source = self.root / 'src/example.rs'
        source.parent.mkdir()
        source.write_text('fn example() {}\n')
        snapshot = self.backend.read('cards:files/src/example.rs')
        self.assertNotIn('mime', snapshot)
        self.assertEqual(snapshot['name'], 'files/src/example.rs')
        self.assertEqual(snapshot['canonical_uri'], 'cards:files/src/example.rs')
        self.assertEqual(snapshot['origin']['path'], str(source))

    def test_external_notes_use_internal_mount_alias(self):
        external = self.root.parent / (self.root.name + '-notes')
        external.mkdir()
        self.addCleanup(lambda: __import__('shutil').rmtree(external))
        __import__('shutil').move(str(self.root / 'notes/C149'), external / 'C149')
        (self.root / '.c.toml').write_text('[notes]\nmode="shared"\npath=' + json.dumps(str(external)) + '\n')
        backend = CardFilesystem(self.root)
        fuse = SimpleNamespace(Operations=object, ROOT_INODE=1)
        ops = operations(backend, fuse)
        alias = ops.inode('cards:alias/C149')
        self.assertEqual(asyncio.run(ops.readlink(alias)), b'notes/C149')
        self.assertEqual(backend.read('cards:C149')['origin']['path'], str(external / 'C149/index.org'))
        self.assertIn('cards:C149/', backend.entries('cards:notes/'))
        docs = self.root / 'docs/context.org'
        docs.parent.mkdir()
        docs.write_text('* Project documentation\n')
        self.assertEqual(backend.resolve('cards:C149', '../../docs/context.org')['uri'], 'file:' + str(docs))
        self.assertEqual(backend.resolve('cards:C149', '../C149/index.org')['uri'], 'cards:C149/index.org')
        # Distinct Git stores must not make a working project link prefer notes Git.
        for repository in (self.root, external):
            subprocess.run(['git', 'init', '-q', str(repository)], check=True)
        backend = CardFilesystem(self.root)
        origin = backend.read('cards:C149')['origin']
        self.assertEqual(origin['repository'], str(external))
        self.assertEqual(origin['link_repository'], str(self.root))
        self.assertEqual(origin['cwd'], str(external / 'C149'))
        self.assertEqual(backend.resolve('cards:C149', 'file-rev:abcdef0:docs/context.org')['uri'], 'file:' + str(docs))
        subprocess.run(['git', '-C', str(self.root), 'add', 'docs/context.org'], check=True)
        subprocess.run(['git', '-C', str(self.root), '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                        '-c', 'commit.gpgsign=false', '-c', 'core.hooksPath=/dev/null', 'commit', '-qm', 'Project docs'], check=True)
        revision = subprocess.check_output(['git', '-C', str(self.root), 'rev-parse', 'HEAD'], text=True).strip()
        docs.unlink()
        docs.parent.rmdir()
        self.assertEqual(backend.resolve('cards:C149', 'file-rev:' + revision + ':docs/context.org'),
                         {'uri': 'file:' + str(docs), 'revision': revision})
        related = self.root.parent / (self.root.name + '-related')
        related.mkdir()
        self.addCleanup(lambda: __import__('shutil').rmtree(related))
        (related / 'related.org').write_text('* Related\n')
        with (self.root / '.c.toml').open('a') as config:
            config.write('[related]\nrepositories=[' + json.dumps(str(related)) + ']\n')
        backend = CardFilesystem(self.root)
        self.assertEqual(backend.resolve('cards:C149', 'file-rev:abcdef0:related.org')['uri'], 'file:' + str(related / 'related.org'))

    def test_controller_launch_serves_two_resources_over_inherited_socket(self):
        viewer = self.root / 'stub-ov'
        viewer.write_text('#!' + sys.executable + '\n' + '''
import json,socket,sys
stream=socket.socket(fileno=int(sys.argv[sys.argv.index('--frontend-fd')+1]))
io=stream.makefile('rwb',buffering=0)
def receive():return json.loads(io.readline())
def send(value):io.write((json.dumps(dict(jsonrpc='2.0',**value))+'\\n').encode())
snapshot=dict(session='s1',connection='e1',busy=False,frames=[dict(id='f0',windows=[dict(id='w0',buffer='b0:1')])],buffers=[dict(id='b0:1',uri='cards:C149/index.org')])
initialize=receive();assert initialize['params']['providers'][0]['schemes']==['cards']
send(dict(id=initialize['id'],result=dict(snapshot,busy=True,frames=[dict(id='f0',windows=[dict(id='w0',buffer=None)])],buffers=[])))
send(dict(id='ov:1',method='fs.read',params=dict(connection='e1',provider='cards',uri='cards:C149')))
reply=receive();assert reply['result']['canonical_uri']=='cards:C149/index.org'
request=receive();assert request['method']=='session.snapshot'
send(dict(id=request['id'],result=dict(snapshot,busy=True)))
request=receive();assert request['method']=='session.snapshot'
send(dict(id=request['id'],result=snapshot))
opened=receive();assert opened['method']=='ui.open' and opened['params']['uri']=='cards:waiting/'
send(dict(id='ov:2',method='fs.read',params=dict(connection='e1',provider='cards',uri='cards:waiting/')))
reply=receive();assert 'origin' not in reply['result']
send(dict(id=opened['id'],result={}))
request=receive();assert request['method']=='session.snapshot'
send(dict(id=request['id'],result=snapshot));io.close();stream.close()
''')
        viewer.chmod(0o755)
        self.assertEqual(launch_viewer(self.backend, ['cards:C149', 'cards:waiting/'], str(viewer)), 0)

    def test_shared_primary_notes_with_project_worktree_has_distinct_link_root(self):
        subprocess.run(['git', 'init', '-q', str(self.root)], check=True)
        subprocess.run(['git', '-C', str(self.root), 'add', 'AGENTS.md', 'notes'], check=True)
        subprocess.run(['git', '-C', str(self.root), '-c', 'user.name=Fixture', '-c', 'user.email=fixture@example.invalid',
                        '-c', 'commit.gpgsign=false', '-c', 'core.hooksPath=/dev/null', 'commit', '-qm', 'Primary notes'], check=True)
        worktree = self.root.parent / (self.root.name + '-worktree')
        subprocess.run(['git', '-C', str(self.root), 'worktree', 'add', '-q', '-b', 'fixture-worktree', str(worktree)], check=True)
        self.addCleanup(lambda: subprocess.run(['git', '-C', str(self.root), 'worktree', 'remove', '--force', str(worktree)], check=True))
        (worktree / '.c.toml').write_text('[notes]\nmode="shared"\npath=' + json.dumps(str(self.root / 'notes')) + '\n')
        docs = worktree / 'docs/context.org'
        docs.parent.mkdir()
        docs.write_text('* Working project docs\n')
        backend = CardFilesystem(worktree)
        self.assertEqual(backend.location.notes_repo[2], backend.location.code_repo[2])
        origin = backend.read('cards:C149')['origin']
        self.assertEqual(origin['repository'], str(self.root))
        self.assertEqual(origin['link_repository'], str(worktree))
        self.assertEqual(origin['path'], str(self.card))
        self.assertEqual(backend.resolve('cards:C149', '../../docs/context.org')['uri'], 'file:' + str(docs))
        self.assertEqual(backend.resolve('cards:C149', 'file-rev:abcdef0:docs/context.org')['uri'], 'file:' + str(docs))

    def test_initial_resource_readiness_has_a_total_deadline(self):
        connection = SimpleNamespace(pump=lambda wait: None)
        with self.assertRaisesRegex(TimeoutError, 'initial resource'):
            await_initial_resource(connection, {'busy': True}, {'cards:C149'}, timeout=0)

    def test_revision_discovery_and_probes_share_one_deadline(self):
        related = self.root.parent / (self.root.name + '-deadline-related')
        related.mkdir()
        self.addCleanup(lambda: __import__('shutil').rmtree(related))
        (self.root / '.c.toml').write_text('[related]\nrepositories=[' + json.dumps(str(related)) + ']\n')
        backend = CardFilesystem(self.root)
        clock = [100.0]
        timeouts = []
        def query(arguments, **options):
            timeouts.append(options['timeout'])
            clock[0] += 2
            discovery = arguments[-1] == '--show-toplevel'
            return SimpleNamespace(returncode=0 if discovery else 1,
                                   stdout=arguments[2] + '\n' if discovery else '')
        with patch('card_fs.time.monotonic', side_effect=lambda: clock[0]), patch('card_fs.subprocess.run', side_effect=query):
            with self.assertRaisesRegex(ValueError, 'lookup timed out'):
                backend.resolve('cards:C149', 'file-rev:abcdef0:missing.org')
        self.assertEqual(timeouts, [5, 3, 1])

    def test_fuse_open_pins_snapshot(self):
        class FuseError(Exception):
            pass
        fuse = SimpleNamespace(Operations=object, ROOT_INODE=1, FUSEError=FuseError,
                               EntryAttributes=SimpleNamespace, FileInfo=SimpleNamespace)
        ops = operations(self.backend, fuse)
        inode = ops.inode('cards:C149/index.org')
        async def exercise():
            handle = await ops.open(inode, os.O_RDONLY)
            first = await ops.read(handle.fh, 0, 10000)
            timestamp = (await ops.getattr(inode)).st_mtime_ns
            self.card.write_text('Replacement')
            self.assertEqual(await ops.read(handle.fh, 0, 10000), first)
            self.assertEqual((await ops.getattr(inode)).st_size, len(first))
            self.assertEqual((await ops.getattr(inode)).st_mtime_ns, timestamp)
            new = await ops.open(ops.inode('cards:C149/index.org'), os.O_RDONLY)
            self.assertEqual(await ops.read(new.fh, 0, 100), b'Replacement')
            with self.assertRaises(FuseError) as failure:
                await ops.open(inode, os.O_WRONLY)
            self.assertEqual(failure.exception.args[0], errno.EROFS)
            await ops.release(handle.fh)
            await ops.release(new.fh)
        asyncio.run(exercise())

    def test_catalog_stops_before_accumulating_reports_over_budget(self):
        for number in range(5):
            (self.card.parent / f'report--{number}.org').write_text('report text')
        original = self.backend.source_bytes
        calls = []
        def capture(uri, **kwargs):
            calls.append(uri)
            return original(uri, **kwargs)
        budget = len(self.card.read_bytes()) + len(b'report text')
        with patch('card_fs.MAX_RETAINED_BYTES', budget), patch.object(self.backend, 'source_bytes', side_effect=capture):
            with self.assertRaisesRegex(ValueError, 'scan byte limit'):
                self.backend.catalog()
        self.assertEqual(len(calls), 3)  # Index, one accepted report, first rejected report.
        for report in self.card.parent.glob('report--*.org'):
            report.write_text('')
        calls.clear()
        with patch('card_fs.MAX_ENTRIES', 5), patch.object(self.backend, 'source_bytes', side_effect=capture):
            with self.assertRaisesRegex(ValueError, 'source limit'):
                self.backend.catalog()
        self.assertEqual(len(calls), 5)

    def test_source_capture_rejects_in_place_metadata_change(self):
        before = self.card.stat()
        after = SimpleNamespace(st_size=before.st_size, st_mtime_ns=before.st_mtime_ns + 1,
                                st_ctime_ns=before.st_ctime_ns)
        with patch('card_fs.os.fstat', side_effect=[before, after]):
            with self.assertRaisesRegex(ValueError, 'changed during snapshot capture'):
                self.backend.read('cards:C149')
        self.assertEqual(self.backend.retained, {})

    def test_fuse_deletion_races_and_open_directory_retention(self):
        class FuseError(Exception):
            pass
        emitted = []
        fuse = SimpleNamespace(Operations=object, ROOT_INODE=1, FUSEError=FuseError,
                               EntryAttributes=SimpleNamespace,
                               readdir_reply=lambda *args: emitted.append(args) or True)
        ops = operations(self.backend, fuse)
        directory = ops.inode('cards:C149/')
        ops.parents[directory] = ops.inode('cards:notes/')
        async def exercise():
            handle = await ops.opendir(directory)
            await ops.forget([(directory, 1)])
            self.assertIn(directory, ops.paths)
            self.assertIn(directory, ops.parents)
            self.card.unlink()
            await ops.readdir(handle, 0, object())
            self.assertEqual(emitted, [])
            with patch.object(ops, 'entries', return_value=['cards:C149/index.org']):
                with self.assertRaises(FuseError) as failure:
                    await ops.lookup(directory, b'index.org')
                self.assertEqual(failure.exception.args[0], errno.ENOENT)
            await ops.releasedir(handle)
            self.assertNotIn(directory, ops.paths)
        asyncio.run(exercise())

    def test_fuse_rejected_directory_reply_releases_unreferenced_snapshot(self):
        fuse = SimpleNamespace(Operations=object, ROOT_INODE=1,
                               EntryAttributes=SimpleNamespace, readdir_reply=lambda *args: False)
        ops = operations(self.backend, fuse)
        directory = ops.inode('cards:C149/')
        async def exercise():
            handle = await ops.opendir(directory)
            await ops.readdir(handle, 0, object())
            self.assertEqual(ops.snapshots, {})
            await ops.releasedir(handle)
        asyncio.run(exercise())
