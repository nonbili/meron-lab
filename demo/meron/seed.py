"""Fill a fresh demo, then serve it.

On a new container this puts mail, calendars and contacts in the demo
accounts on the mail server, and adds those accounts to Meron's profile by
talking to meron-core directly: in a demo, meron-web itself refuses to add
accounts. Then it runs meron-web.

Everyone and everything here is made up.
"""

import base64
import hashlib
import imaplib
import json
import os
import shutil
import struct
import subprocess
import sys
import time
import urllib.parse
import urllib.request
import uuid
import zlib
from datetime import datetime, timedelta, timezone
from email import message_from_bytes
from email.message import EmailMessage
from email.utils import format_datetime
from pathlib import Path

import avatars

MERON = Path('/opt/meron')
HOME = Path.home()
PROFILE = HOME / '.config/meron-web'
SEEDED = PROFILE / '.demo-seeded'

DOMAIN = os.environ['DEMO_DOMAIN']
MAIL_HOST = os.environ['DEMO_MAIL_HOST']
PASSWORD = os.environ['DEMO_MAIL_PASSWORD']
DAV = f'http://{MAIL_HOST}:8080'

NOW = datetime.now(timezone.utc).replace(second=0, microsecond=0)

PEOPLE = {
    'alice': {'name': 'Alice Moreau', 'title': 'Designer', 'phone': '+1 555 0101'},
    'bob': {'name': 'Bob Tanaka', 'title': 'Print producer', 'phone': '+1 555 0102'},
    'carol': {'name': 'Carol Nguyen', 'title': 'Studio manager', 'phone': '+1 555 0103'},
}
STUDIO = 'Pinecone Studio'


def email(user):
    return f'{user}@{DOMAIN}'


def address(user):
    return f'{PEOPLE[user]["name"]} <{email(user)}>'


def fixed_id(*parts):
    """The same id for the same thing each time the seed runs, so a seed run
    again after failing partway finds what the first one made."""
    return str(uuid.uuid5(uuid.NAMESPACE_URL, '/'.join((DOMAIN, *parts))))


def log(message):
    print(f'demo seed: {message}', flush=True)


# --- Mail -------------------------------------------------------------------


def ago(**delta):
    return NOW - timedelta(**delta)


def png(width=320, height=200, colors=((37, 99, 235), (219, 39, 119))):
    """A small gradient picture, for attachments."""
    rows = b''
    for y in range(height):
        t = y / (height - 1)
        pixel = bytes(round(a + (b - a) * t) for a, b in zip(*colors))
        rows += b'\0' + pixel * width

    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))

    header = struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)
    return b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', header) + chunk(b'IDAT', zlib.compress(rows)) + chunk(b'IEND', b'')


class Mailboxes:
    """Mail to put in each demo account, by folder."""

    def __init__(self):
        self.folders = {}  # (user, folder) -> [(message, flags, date)]
        self.sent = 0

    def put(self, user, folder, message, date, seen):
        self.folders.setdefault((user, folder), []).append((message, '(\\Seen)' if seen else '()', date))

    def send(self, sender, to, subject, text, *, date, cc=(), html=None, reply_to=None, unread=(),
             attachments=(), message_id=None, extra=None, folder='INBOX'):
        """A message between demo accounts (or from outside, when sender has a
        space or no @demo address): in the sender's Sent Items and each
        recipient's Inbox, read unless the recipient is in unread."""
        message = EmailMessage()
        message['From'] = address(sender) if sender in PEOPLE else sender
        message['To'] = ', '.join(address(u) if u in PEOPLE else u for u in to)
        if cc:
            message['Cc'] = ', '.join(address(u) for u in cc)
        message['Subject'] = subject
        message['Date'] = format_datetime(date)
        self.sent += 1
        message['Message-ID'] = message_id or f'<{fixed_id("message", str(self.sent))}@{DOMAIN}>'
        if reply_to is not None:
            references = (reply_to.get('References', '') + ' ' + reply_to['Message-ID']).strip()
            message['In-Reply-To'] = reply_to['Message-ID']
            message['References'] = references
        message.set_content(text)
        if html:
            message.add_alternative(html, subtype='html')
        for filename, kind, data in attachments:
            maintype, subtype = kind.split('/')
            message.add_attachment(data, maintype=maintype, subtype=subtype, filename=filename)
        if extra:
            extra(message)
        if sender in PEOPLE:
            self.put(sender, 'Sent Items', message, date, True)
        for user in [*to, *cc]:
            if user in PEOPLE and user != sender:
                self.put(user, folder, message, date, user not in unread)
        return message


def local(moment):
    """A time with no zone: 10:00 is 10:00 wherever the visitor is."""
    return moment.strftime('%Y%m%dT%H%M%S')


def invitation(organizer, attendees, summary, start, minutes, location):
    uid = f'{fixed_id("invitation", summary)}@{DOMAIN}'
    stamp = f'{NOW:%Y%m%dT%H%M%SZ}'
    at = local

    lines = [
        'BEGIN:VCALENDAR', 'VERSION:2.0', 'PRODID:-//Meron demo//EN', 'METHOD:REQUEST',
        'BEGIN:VEVENT', f'UID:{uid}', f'DTSTAMP:{stamp}', f'DTSTART:{at(start)}',
        f'DTEND:{at(start + timedelta(minutes=minutes))}', f'SUMMARY:{summary}', f'LOCATION:{location}',
        f'ORGANIZER;CN={PEOPLE[organizer]["name"]}:mailto:{email(organizer)}',
        *[f'ATTENDEE;CN={PEOPLE[u]["name"]};PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{email(u)}' for u in attendees],
        'END:VEVENT', 'END:VCALENDAR',
    ]
    return uid, '\r\n'.join(lines) + '\r\n'


def mail():
    boxes = Mailboxes()

    # A catalogue being made, over two days, with a proof attached.
    first = boxes.send(
        'bob', ['alice'], 'Spring catalogue: first proofs',
        'Hi Alice,\n\nThe printer sent the first proofs for the spring catalogue. '
        'Colours on pages 4 to 7 look a little warm to me. Could you have a look '
        'before Thursday?\n\nBob',
        date=ago(days=2, hours=3), attachments=[('proof-page-4.png', 'image/png', png())])
    second = boxes.send(
        'alice', ['bob'], 'Re: Spring catalogue: first proofs',
        'Thanks Bob. Agreed on the warmth: the cover blue drifted too. I\'ll mark '
        'up the pages tonight and send them back.\n\nAlice',
        date=ago(days=2, hours=1), reply_to=first)
    third = boxes.send(
        'bob', ['alice'], 'Re: Spring catalogue: first proofs',
        'Great. The printer can do a second round on Wednesday if we get back to '
        'them by noon.',
        date=ago(days=1, hours=20), reply_to=second)
    boxes.send(
        'bob', ['alice'], 'Re: Spring catalogue: first proofs',
        'Second proofs are in, and the blue is right this time. One question left: '
        'matte or gloss for the cover?',
        date=ago(hours=2), reply_to=third, unread={'alice'},
        attachments=[('proof-cover-v2.png', 'image/png', png(colors=((14, 116, 144), (250, 204, 21))))])

    # Lunch, chat style.
    lunch = boxes.send('carol', ['alice', 'bob'], 'Lunch on Friday?',
                       'Shall we try the new noodle place on Friday? 12:30?',
                       date=ago(hours=5), unread={'alice'})
    reply = boxes.send('bob', ['carol', 'alice'], 'Re: Lunch on Friday?', 'I\'m in!',
                       date=ago(hours=4, minutes=40), reply_to=lunch, unread={'alice'})
    boxes.send('carol', ['alice', 'bob'], 'Re: Lunch on Friday?', 'Booked a table for three.',
               date=ago(hours=4, minutes=10), reply_to=reply, unread={'alice', 'bob'})

    # A meeting invitation.
    planning = (NOW + timedelta(days=3)).replace(hour=14, minute=0)
    _, ics = invitation('carol', ['alice', 'bob'], 'Quarterly planning', planning, 60, 'Studio, big table')

    def calendar_part(message):
        message.add_attachment(ics.encode(), maintype='text', subtype='calendar',
                               params={'method': 'REQUEST'}, filename='invite.ics')

    boxes.send('carol', ['alice', 'bob'], 'Invitation: Quarterly planning',
               f'Let\'s plan next quarter together on {planning:%A, %B %d} at 14:00.\n\n'
               'Bring one idea you\'d like us to try.\n\nCarol',
               date=ago(hours=7), unread={'alice', 'bob'}, extra=calendar_part)

    # Mail from outside: replies to these addresses are refused in the demo.
    boxes.send(
        'The Weekly Letterpress <letters@example.org>', ['alice'], 'Issue 48: paper that remembers',
        'This week: why cotton paper ages so well, a visit to a type foundry, and three '
        'tools we keep reaching for.',
        html='<div style="font-family:Georgia,serif;max-width:560px;margin:auto">'
             '<h1 style="font-weight:normal">The Weekly Letterpress</h1>'
             '<p style="color:#666">Issue 48</p><h2>Paper that remembers</h2>'
             '<p>Cotton paper keeps its colour for centuries. We asked a conservator why, '
             'and what that means for the things we print today.</p>'
             '<h2>A visit to the foundry</h2><p>Lead, brass and patience: an afternoon '
             'watching type being cast by hand.</p>'
             '<h2>Three tools</h2><ol><li>A bone folder</li><li>A good loupe</li>'
             '<li>A steel ruler with no numbers</li></ol></div>',
        date=ago(days=1, hours=6))
    boxes.send(
        'Parcel Post <no-reply@example.com>', ['alice'], 'Your parcel is on its way',
        'Parcel 7Q-2048-PC left our depot this morning and should arrive tomorrow '
        'between 9:00 and 13:00.',
        date=ago(hours=9))
    boxes.send(
        'Billing <billing@example.net>', ['alice'], 'Your invoice for this month',
        'Hello Alice,\n\nYour invoice is attached. Thank you for choosing us.\n\nThe billing team',
        date=ago(days=3), attachments=[('invoice.csv', 'text/csv',
                                        b'item,quantity,price\nPaper samples,3,12.00\nShipping,1,4.50\n')])

    # Older mail between the three of them.
    book = boxes.send('carol', ['alice', 'bob'], 'Book club: next pick',
                      'Three ideas for next month. Vote by replying with a number:\n\n'
                      '1. A history of the colour blue\n2. A novel set in a print shop\n'
                      '3. A field guide to mushrooms',
                      date=ago(days=4))
    boxes.send('alice', ['carol', 'bob'], 'Re: Book club: next pick', '2, please!',
               date=ago(days=4) + timedelta(minutes=25), reply_to=book)
    boxes.send('bob', ['alice'], 'Photos from the paper mill',
               'A few pictures from Saturday\'s visit. The drying room was my favourite.',
               date=ago(days=5), attachments=[('drying-room.png', 'image/png', png(colors=((120, 113, 108), (245, 245, 244))))])
    boxes.send('alice', ['carol'], 'Studio keys',
               'I\'ve left the spare keys in the top drawer of the front desk.',
               date=ago(days=6))
    boxes.send('carol', ['bob'], 'Supplier contact',
               'Here are the details for the new paper supplier we talked about. '
               'They can deliver on Mondays.',
               date=ago(days=1, hours=2), unread={'bob'})

    # Alice's work, sorted into the folders her kanban board shows.
    boxes.send('Priya Shah <priya@example.org>', ['alice'], 'Tea photos for the catalogue',
               'Hi Alice,\n\nHere are the photos of the new spring blends. The jasmine one is my '
               'favourite for the cover, but I trust your eye.\n\nPriya',
               date=ago(hours=6), folder='To do', unread={'alice'},
               attachments=[('jasmine-blend.png', 'image/png', png(colors=((132, 204, 22), (254, 249, 195))))])
    boxes.send('carol', ['alice'], 'Order kraft paper before Friday',
               'We\'re down to the last box of kraft paper. Could you order more before Friday? '
               'Eli has the prices.',
               date=ago(days=1, hours=4), folder='To do')
    boxes.send('Eli Novak <eli@papermill.example.net>', ['alice'], 'Paper samples on the way',
               'Hello Alice,\n\nThe cotton and recycled samples left today. You should have them '
               'by Thursday. Let me know which weight works for the catalogue.\n\nEli',
               date=ago(days=1, hours=8), folder='In progress')
    boxes.send('Dana Ortiz <dana@riverside-print.example.com>', ['alice'], 'Proofs approved, press booked',
               'All set: the catalogue goes on the big press next Wednesday morning. '
               'Come by if you want to see the first sheets.',
               date=ago(days=2, hours=5), folder='Done')
    boxes.send('Priya Shah <priya@example.org>', ['alice'], 'Thank you for the new labels!',
               'The labels arrived and they look wonderful on the tins. Thank you!',
               date=ago(days=6), folder='Done')
    return boxes


def kanban_boards():
    """Alice's work as a board, and everyone's inbox side by side."""
    def column(user, folder):
        return {'accountId': email(user), 'folderId': folder}

    return [
        {'id': 'kb-spring-catalogue', 'name': 'Spring catalogue',
         'columns': [column('alice', folder) for folder in ('INBOX', 'To do', 'In progress', 'Done')]},
        {'id': 'kb-studio-inboxes', 'name': 'Studio inboxes',
         'columns': [column(user, 'INBOX') for user in PEOPLE]},
    ]


def message_ids(imap, folder):
    """The Message-IDs in a folder (Stalwart's search doesn't find them)."""
    status, count = imap.select(folder, readonly=True)
    if status != 'OK':
        raise RuntimeError(f'select {folder}: {count}')
    if not int(count[0]):
        return set()
    status, data = imap.fetch('1:*', '(BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])')
    if status != 'OK':
        raise RuntimeError(f'fetch {folder}: {data}')
    ids = set()
    for part in data:
        if isinstance(part, tuple):
            header = message_from_bytes(part[1])['Message-ID']
            if header:
                ids.add(header.strip())
    return ids


def append_mail(boxes):
    by_user = {}
    for (user, folder), messages in boxes.folders.items():
        by_user.setdefault(user, []).append((folder, messages))
    for user, folders in by_user.items():
        imap = imaplib.IMAP4(MAIL_HOST, 143)
        imap.login(email(user), PASSWORD)
        added = 0
        for folder, messages in folders:
            quoted = f'"{folder}"'
            if folder != 'INBOX':
                imap.create(quoted)  # refused when it's there already: fine
            # What a seed that failed partway left there.
            there = message_ids(imap, quoted)
            for message, flags, date in sorted(messages, key=lambda item: item[2]):
                if message['Message-ID'] in there:
                    continue
                status, answer = imap.append(quoted, flags, imaplib.Time2Internaldate(date.timestamp()),
                                             message.as_bytes())
                if status != 'OK':
                    raise SystemExit(f'append to {folder} for {user} failed: {answer}')
                added += 1
        imap.logout()
        log(f'{email(user)}: {added} messages')


# --- Calendars and contacts -------------------------------------------------


def dav_put(user, path, name, body, kind):
    """Writes the item, or writes it again if a seed that failed partway did."""
    url = f'{DAV}/dav/{path}/{urllib.parse.quote(email(user))}/default/{name}.{kind}'
    request = urllib.request.Request(url, data=body.encode(), method='PUT', headers={
        'Authorization': 'Basic ' + base64.b64encode(f'{email(user)}:{PASSWORD}'.encode()).decode(),
        'Content-Type': 'text/calendar' if kind == 'ics' else 'text/vcard',
    })
    urllib.request.urlopen(request, timeout=30).close()


def event(summary, start, minutes=60, *, all_day=False, rrule=None, location=None, description=None, todo=False):
    at = local
    lines = ['BEGIN:VCALENDAR', 'VERSION:2.0', 'PRODID:-//Meron demo//EN',
             'BEGIN:VTODO' if todo else 'BEGIN:VEVENT', f'UID:{fixed_id("event", summary)}@{DOMAIN}',
             f'DTSTAMP:{NOW:%Y%m%dT%H%M%SZ}', f'SUMMARY:{summary}']
    if todo:
        lines.append(f'DUE:{at(start)}')
    elif all_day:
        lines += [f'DTSTART;VALUE=DATE:{start:%Y%m%d}', f'DTEND;VALUE=DATE:{start + timedelta(days=minutes):%Y%m%d}']
    else:
        lines += [f'DTSTART:{at(start)}', f'DTEND:{at(start + timedelta(minutes=minutes))}']
    if rrule:
        lines.append(f'RRULE:{rrule}')
    if location:
        lines.append(f'LOCATION:{location}')
    if description:
        lines.append(f'DESCRIPTION:{description}')
    lines += ['END:VTODO' if todo else 'END:VEVENT', 'END:VCALENDAR']
    return '\r\n'.join(lines) + '\r\n'


def day(offset, hour, minute=0):
    return (NOW + timedelta(days=offset)).replace(hour=hour, minute=minute)


def calendars():
    plans = {
        'alice': [
            event('Design review', day(1, 10), 60, location='Studio'),
            event('Yoga', day(-6, 18), 60, rrule='FREQ=WEEKLY;COUNT=12'),
            event('Dentist', day(4, 9, 30), 45),
            event('Studio offsite', day(8, 0), 2, all_day=True, location='Lakeside cabin'),
            event('Send marked-up proofs to Bob', day(1, 17), todo=True),
            event('Order paper samples', day(3, 12), todo=True),
        ],
        'bob': [
            event('Print shop visit', day(2, 11), 90, location='Riverside Print'),
            event('Running club', day(-5, 7), 60, rrule='FREQ=WEEKLY;COUNT=12'),
        ],
        'carol': [
            event('Budget check-in', day(1, 15), 30),
            event('Studio offsite', day(8, 0), 2, all_day=True, location='Lakeside cabin'),
        ],
    }
    for user, items in plans.items():
        for item in items:
            uid = next(line for line in item.splitlines() if line.startswith('UID:'))
            dav_put(user, 'cal', uid.removeprefix('UID:').split('@')[0], item, 'ics')
        log(f'{email(user)}: {len(items)} calendar items')


def card(name, address, phone, org, title, note):
    given, family = name.split(' ', 1)
    return '\r\n'.join([
        'BEGIN:VCARD', 'VERSION:3.0', f'UID:{fixed_id("contact", address)}', f'FN:{name}', f'N:{family};{given};;;',
        f'EMAIL;TYPE=WORK:{address}', f'TEL;TYPE=WORK:{phone}', f'ORG:{org}', f'TITLE:{title}',
        f'NOTE:{note}', 'END:VCARD',
    ]) + '\r\n'


# People outside the demo: mail to them is refused, as to any outside address.
OUTSIDE = [
    ('Dana Ortiz', 'dana@riverside-print.example.com', '+1 555 0141', 'Riverside Print', 'Press operator',
     'Runs the big press on Wednesdays.'),
    ('Eli Novak', 'eli@papermill.example.net', '+1 555 0152', 'Northfield Paper Mill', 'Sales',
     'New paper supplier. Delivers on Mondays.'),
    ('Priya Shah', 'priya@example.org', '+1 555 0163', 'Shah & Daughters Tea', 'Founder',
     'Client: spring catalogue.'),
]


def contacts():
    notes = {
        'alice': 'Takes her coffee black. Knows every typeface by name.',
        'bob': 'Ask him about the paper mill.',
        'carol': 'Keeps the studio running. Book club organiser.',
    }
    for user in PEOPLE:
        cards = [card(p['name'], email(other), p['phone'], STUDIO, p['title'], notes[other])
                 for other, p in PEOPLE.items() if other != user]
        cards += [card(*person) for person in OUTSIDE]
        for item in cards:
            uid = next(line for line in item.splitlines() if line.startswith('UID:'))
            dav_put(user, 'card', uid.removeprefix('UID:'), item, 'vcf')
        log(f'{email(user)}: {len(cards)} contacts')


# --- Meron's profile ----------------------------------------------------------


def core_env():
    cache = HOME / '.cache/meron-web'
    return {
        **os.environ,
        # As meron-web starts its core (desktop/sidecar.go, sidecarEnv).
        'MERON_CORE_DB': str(PROFILE / 'meron.db'),
        'MERON_MEDIA_DIR': str(cache / 'attachments'),
        'MERON_SECURE_MEDIA_DIR': str(cache / 'secure-media'),
        'MERON_APP_NAME': 'Meron',
        'MERON_KEYRING': 'file',
    }


class Core:
    def __init__(self):
        PROFILE.mkdir(parents=True, exist_ok=True)
        self.process = subprocess.Popen([str(MERON / 'meron-core')], env=core_env(), text=True,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.next_id = 0

    def call(self, method, params):
        self.next_id += 1
        self.process.stdin.write(json.dumps({'id': self.next_id, 'method': method, 'params': params}) + '\n')
        self.process.stdin.flush()
        for line in self.process.stdout:
            try:
                answer = json.loads(line)
            except ValueError:
                continue
            if answer.get('id') != self.next_id:
                continue
            if answer.get('error') is not None:
                raise SystemExit(f'{method} failed: {answer["error"]}')
            return answer.get('result')
        raise SystemExit(f'meron-core exited during {method}')

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=60)


def account_avatar(user):
    """The account's own picture, where Meron keeps those it's given
    (desktop/paste_image.go, writeAvatarFile)."""
    folder = email(user).replace('@', '-').replace('.', '-')
    path = PROFILE / 'media/avatars' / folder / f'{user}.png'
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(avatars.PEOPLE[user]())
    return f'/media/avatars/{folder}/{user}.png'


def sender_pictures():
    """Pictures for senders, put where meron-core keeps those it looked up
    (meron-core/src/avatar/disk.rs): it can't look any up here."""
    root = HOME / '.cache/meron-web/attachments/_sender-avatars'
    root.mkdir(parents=True, exist_ok=True, mode=0o700)

    def sha(text):
        return hashlib.sha256(text.encode()).hexdigest()

    senders = {email(user): ('gravatar', draw) for user, draw in avatars.PEOPLE.items()}
    for address, (kind, draw) in {**senders, **avatars.OTHERS}.items():
        url = f'https://{DOMAIN}/pictures/{address}'
        data = 'data:image/png;base64,' + base64.b64encode(draw()).decode()
        (root / f'{sha(url)}.img').write_text(data)
        # One for each size the app asks for: twice the size it shows.
        for shown in range(8, 129):
            (root / f'{sha(f"sender:{address}:{shown * 2}")}.ref').write_text(f'{kind}:{sha(url)}')


def profile():
    # What a seed that failed partway left: started again from nothing.
    shutil.rmtree(PROFILE, ignore_errors=True)
    shutil.rmtree(HOME / '.cache/meron-web', ignore_errors=True)
    core = Core()
    # Show the pictures below.
    core.call('app.prefsSet', {'key': 'show_real_avatars', 'value': True, 'seq': 1, 'session': 'demo-seed'})
    core.call('app.prefsSet', {'key': 'kanban_boards', 'value': kanban_boards(), 'seq': 1, 'session': 'demo-seed'})
    sender_pictures()
    for user, person in PEOPLE.items():
        # As account.addPassword passes it on (desktop/accounts.go).
        core.call('account.connect', {
            'id': email(user), 'host': MAIL_HOST, 'port': 143, 'user': email(user), 'password': PASSWORD,
            'tls': False, 'starttls': False, 'smtp_host': MAIL_HOST, 'smtp_port': 587, 'smtp_tls': False,
            'smtp_starttls': False, 'email': email(user), 'display_name': person['name'],
            'sender_name': person['name'], 'provider': 'custom',
        })
        core.call('account.setAvatar', {'account': email(user), 'avatar_url': account_avatar(user)})
        # The unified inbox is Alice's: everyone else's is a click away, and
        # mail between them shows once.
        core.call('account.setUnified', {'id': email(user), 'enabled': user == 'alice'})
        login = {'server_url': f'{DAV}/', 'username': email(user), 'password': PASSWORD}
        core.call('caldav.add', {**login, 'display_name': person['name']})
        added = core.call('carddav.add', login)
        core.call('carddav.sync', {'account_id': added['account_id']})
        log(f'{email(user)} added to Meron')
    core.close()


# --- Start ------------------------------------------------------------------


def wait_for_mail_server():
    for _ in range(120):
        try:
            imap = imaplib.IMAP4(MAIL_HOST, 143)
            imap.login(email(next(iter(PEOPLE))), PASSWORD)
            imap.logout()
            return
        except (OSError, imaplib.IMAP4.error):
            time.sleep(1)
    raise SystemExit(f'mail server {MAIL_HOST} never let the demo sign in')


def main():
    if not SEEDED.exists():
        wait_for_mail_server()
        append_mail(mail())
        calendars()
        contacts()
        profile()
        SEEDED.touch()
        log('done')
    os.execv(MERON / 'meron-web', [str(MERON / 'meron-web'), *sys.argv[1:]])


if __name__ == '__main__':
    main()
