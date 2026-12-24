# Reporting a security problem

Report it privately: on this repository's **Security** tab, choose **Report a vulnerability**. Do not open a public issue or pull request for it.

Say:

- what someone could do with it, and what they need first (such as the Device itself, a Store, or the same network);
- the steps that show it;
- which version or commit of FriDrive, and which system (Linux or Mac).

Never send your Recovery phrase, the files in FriDrive's `keys` and `replaced` folders, or private files; make a Library with made-up files to show the problem.

You get an answer within a week. FriDrive is in beta and pays no bounty.

## Supported versions

Only the newest beta is supported.

## In scope

The Agent, the `fri` command line, the app, and the formats of what FriDrive keeps in Stores.

## Already known

These need no report; a way to do more than they say does.

- **A removed Device keeps the Library's key.** Removing a Device does not change the key or delete it there. Whoever holds that Device can still read the Copies in its Vault, and those in any Store they can still get at.
- **The keys on a Device are plain files.** They are in FriDrive's `keys` folder, readable only by your user account, and are not in the system keychain. Anything running as you, or anyone who can read an unencrypted disk, can read them.
- **Relay servers see a Device's public key, its network address and when it is online.** Devices find and reach each other with the help of the public relay and address lookup servers of [iroh](https://iroh.computer). These also see which Devices reach each other, and anyone who knows a Device's public key can ask them which relay it uses. They never get a private key, and what the Devices send each other through them is encrypted from Device to Device.
