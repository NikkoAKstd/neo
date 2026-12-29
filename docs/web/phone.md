# On a phone

[All the pages about the interface](../web.md).

- The bar at the bottom shows Dashboard, Chat, Projects and Tasks, plus **More** for the rest, the search and the theme.
- **On the home screen**: open neo in Safari or Chrome, then *Share › Add to Home Screen*. It opens full screen. After an update that changes the icon, delete the old shortcut and create it again.

<img src="../assets/screenshots/web/chat-mobile-en.png" alt="Chat on a phone" width="320">

## Offline reading

Settings › Appearance › *Offline reading* keeps the text of your last 20 conversations on this device. Without a network, or if the server is down, neo then opens the list of these copies instead of an error page; when the server answers again, **Back to neo** returns to the page you were opening. You read, you do not write: no images, files or sending. The copies are updated on connection and after each answer.

- **Before turning it on**: neo does not encrypt the copies. Whoever opens this browser can read them; recognized secrets are masked in them. Turning it off erases everything, and an access that is withdrawn erases them at the next connection. It needs a page in https.
- A browser can erase the data of a site that is rarely visited (Safari: after 7 days). Added to the home screen, the application keeps it.

![Without a network: the latest conversations, kept on the phone](../assets/screenshots/web/offline-mobile-en.png)

## Notifications

Settings › Appearance › *Notifications on this phone*. A notification arrives **with the application closed** when a turn of more than 10 s ends, when it fails, or when an approval or a question is waiting; touching it opens the conversation.

- **Answering without opening neo**: the notification of an approval has two buttons, to allow once and to refuse. The first only appears if the whole request fits in the notification. A lasting approval is only given in the application. On an iPhone, Apple shows no buttons: touching the notification opens the request.
- **iPhone**: iOS 16.4 or later, and neo **added to the home screen**, opened from its icon.
- **Path**: the server posts to the browser's push service (Apple, Google, Mozilla, Microsoft), with the message **encrypted end to end**: only the phone reads the title and the text. The server must be able to reach these hosts in https.
- **Scope**: all the server's conversations notify all the subscribed devices (32 at most). In [enterprise mode](../enterprise.md#separate-conversations), each person is only notified of their own. A cron or Kanban run only notifies if it fails.
- **Storage**: `<data_dir>/plugin-data/web-push/`. Deleting `vapid.pk8` unsubscribes all the phones. `NEO_WEBPUSH_SUBJECT` (https or mailto) replaces the default contact.
