import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { MockReply } from "../../test/mockApi.ts";
import { installFakeCamera, uninstallFakeBrowser } from "../kiosk/testing/fakeBrowser.ts";
import { captureFrame } from "../kiosk-scan/frameCapture.ts";
import { installFakeScanSocket } from "../kiosk-scan/testing/fakeScanSocket.ts";
import { NEW_VISITOR, VISIT, visitorCheckedInFixture, visitorFixture } from "./testing/fixtures.ts";
import { fillVisit, fillVisitor } from "./testing/visitorForm.ts";
import {
  bodiesOf,
  CHECK_IN,
  checkInButton,
  conflict,
  drawer,
  DUPLICATE,
  found,
  inTurn,
  NOBODY,
  openDrawer,
  openNewForm,
  PERSON,
  pickReturning,
  REGISTER,
  SEARCH,
  stationApi,
  type User,
} from "./testing/visitorStation.ts";

vi.mock("../kiosk-scan/frameCapture.ts", () => ({ captureFrame: vi.fn() }));

const DONE: MockReply = { body: visitorCheckedInFixture() };
const ADULT = {
  consent: true,
  date_of_birth: "1990-05-17",
  guardian_name: null,
  guardian_relationship: null,
};
/** The nth picture the fake camera gives, as it is sent. */
const photo = (n: number) => `data:image/jpeg;base64,${btoa(String.fromCharCode(0xff, 0xd8, n))}`;
const refusal = (error: string, message: string, extra: object = {}): MockReply => ({
  status: 422,
  body: { error, message, ...extra },
});
const retake = (...photos: Array<{ index: number; code: string; message: string }>) =>
  refusal("photo_retake_required", "Retake the marked photos, or continue without biometrics.", { photos });

const button = (name: string | RegExp) => within(drawer()).getByRole("button", { name });
const yes = () => screen.getByRole("radio", { name: "Yes, they agree" });
const no = () => screen.getByRole("radio", { name: "No, use the pass" });
const birthDate = () => screen.getByLabelText("Date of birth");
const setBirthDate = (value: string) => fireEvent.change(birthDate(), { target: { value } });
const guardianName = () => screen.queryByLabelText("Guardian's full name");
const photoHeading = () => screen.queryByRole("heading", { name: "Photos for face recognition" });
const checkedIn = () => within(drawer()).findByText(/Checked in at/);

async function newVisitorToConsent(user: User) {
  await openNewForm(user);
  await fillVisitor(user);
  await fillVisit(user);
  await user.click(button("Continue"));
}
async function agreeAsAdult(user: User) {
  await user.click(yes());
  setBirthDate(ADULT.date_of_birth);
  await user.click(button("Continue to photos"));
}
async function take(user: User, name: string) {
  await waitFor(() => expect(button(name)).toBeEnabled());
  await user.click(button(name));
}
async function returningToConsent(user: User) {
  await pickReturning(user);
  await fillVisit(user);
  await user.click(button("Continue"));
}

describe("Visitor opt-in biometrics", () => {
  let setItem: ReturnType<typeof vi.spyOn>;
  let camera: ReturnType<typeof installFakeCamera>;

  beforeEach(() => {
    let taken = 0;
    vi.mocked(captureFrame)
      .mockReset()
      .mockImplementation(async () => {
        taken += 1;
        return new Uint8Array([0xff, 0xd8, taken]).buffer;
      });
    camera = installFakeCamera();
    installFakeScanSocket();
    setItem = vi.spyOn(Storage.prototype, "setItem");
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  it("fr_011 nfr_003 asks with No picked, and then checks in with the pass and no photo step", async () => {
    const fetchMock = stationApi({ [`POST ${SEARCH}`]: NOBODY });
    const user = await openDrawer();
    await newVisitorToConsent(user);

    expect(screen.getByRole("heading", { name: "Face recognition (optional)" })).toHaveFocus();
    expect(no()).toBeChecked();
    expect(yes()).not.toBeChecked();
    expect(screen.queryByLabelText("Date of birth")).not.toBeInTheDocument();
    await user.click(checkInButton());

    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, REGISTER)).toEqual([{ ...NEW_VISITOR, ...VISIT }]);
    expect(captureFrame).not.toHaveBeenCalled();
  });

  it("fr_012 skips consent and photos for a returning Visitor with active biometrics", async () => {
    const fetchMock = stationApi({ [`POST ${SEARCH}`]: found(true) });
    const user = await openDrawer();
    await pickReturning(user);
    await fillVisit(user);
    expect(screen.queryByRole("button", { name: "Continue" })).not.toBeInTheDocument();
    await user.click(checkInButton());

    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, CHECK_IN)).toEqual([{ person_id: PERSON, ...VISIT }]);
  });

  it("fr_011 fr_012 nfr_004 asks a returning Visitor without active biometrics and sends consent, photos, and check-in at once", async () => {
    const fetchMock = stationApi({ [`POST ${SEARCH}`]: found(false) });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);

    expect(within(drawer()).getByRole("img", { name: "Face guide" })).toBeInTheDocument();
    // The Kiosk's own stream, not a second camera.
    expect(camera.getUserMedia).toHaveBeenCalledTimes(1);
    expect(checkInButton()).toBeDisabled();
    for (const n of [1, 2, 3]) {
      await take(user, `Take photo ${n}`);
      expect(await screen.findByRole("img", { name: `Photo ${n}` })).toBeInTheDocument();
    }
    expect(button("Photos taken")).toBeDisabled();
    await user.click(button("Remove photo 2"));
    expect(screen.queryByRole("button", { name: "Remove photo 1" })).not.toBeInTheDocument();
    await user.click(checkInButton());

    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, CHECK_IN)).toEqual([
      { person_id: PERSON, ...VISIT, biometrics: { ...ADULT, photos: [photo(1), photo(3)] } },
    ]);
    expect(setItem).not.toHaveBeenCalled();
    expect(window.localStorage).toHaveLength(0);
  }, 10_000);

  it("fr_011 nfr_003 stops a minor without Guardian Consent before photos and lets them in with the pass", async () => {
    const fetchMock = stationApi({ [`POST ${SEARCH}`]: NOBODY });
    const user = await openDrawer();
    await newVisitorToConsent(user);
    await user.click(yes());
    await user.click(button("Continue to photos"));
    expect(screen.getByText("Enter the full date of birth.")).toBeInTheDocument();
    expect(birthDate()).toHaveFocus();

    // Ticked as an adult on the form, but the date of birth says otherwise.
    expect(guardianName()).not.toBeInTheDocument();
    setBirthDate(`${new Date().getFullYear() - 10}-01-01`);
    expect(guardianName()).toBeInTheDocument();
    await user.click(button("Continue to photos"));
    expect(screen.getByText(/Enter the guardian's full name/)).toBeInTheDocument();
    expect(guardianName()).toHaveFocus();
    await user.type(guardianName() as HTMLElement, "Lito Reyes");
    await user.click(button("Continue to photos"));
    expect(screen.getByText(/Enter how the guardian is related/)).toBeInTheDocument();
    expect(photoHeading()).not.toBeInTheDocument();

    await user.click(button("Continue without biometrics"));
    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, REGISTER)).toEqual([{ ...NEW_VISITOR, ...VISIT }]);
    expect(captureFrame).not.toHaveBeenCalled();
  });

  it("fr_011 nfr_003 sends Guardian Consent for a Visitor ticked as a minor", async () => {
    const fetchMock = stationApi({ [`POST ${SEARCH}`]: NOBODY });
    const user = await openDrawer();
    await openNewForm(user);
    await fillVisitor(user);
    await user.click(screen.getByRole("radio", { name: "Minor, under 18" }));
    await fillVisit(user);
    await user.click(button("Continue"));
    await user.click(yes());
    const dateOfBirth = `${new Date().getFullYear() - 10}-01-01`;
    setBirthDate(dateOfBirth);
    await user.type(guardianName() as HTMLElement, "Lito Reyes");
    await user.type(screen.getByLabelText("Relationship to the Visitor"), "Father{Enter}");
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());

    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, REGISTER)).toEqual([
      {
        ...NEW_VISITOR,
        ...VISIT,
        is_minor: true,
        biometrics: {
          consent: true,
          date_of_birth: dateOfBirth,
          guardian_name: "Lito Reyes",
          guardian_relationship: "Father",
          photos: [photo(1)],
        },
      },
    ]);
  });

  it("fr_011 nfr_003 goes back for Guardian Consent when the server finds the Visitor under 18, and keeps the photos", async () => {
    const message = "A minor needs Guardian Consent.";
    const fetchMock = stationApi({
      [`POST ${SEARCH}`]: found(false),
      [`POST ${CHECK_IN}`]: inTurn(refusal("guardian_consent_required", message), DONE),
    });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());

    expect(await screen.findByText(message)).toBeInTheDocument();
    expect(guardianName()).toHaveFocus();
    expect(guardianName()).toHaveAccessibleDescription(message);
    await user.type(guardianName() as HTMLElement, "Lito Reyes");
    await user.type(screen.getByLabelText("Relationship to the Visitor"), "Father");
    await user.click(button("Continue to photos"));
    expect(screen.getByRole("img", { name: "Photo 1" })).toBeInTheDocument();
    await user.click(checkInButton());
    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, CHECK_IN).map((body) => body.biometrics)).toEqual([
      { ...ADULT, photos: [photo(1)] },
      { ...ADULT, guardian_name: "Lito Reyes", guardian_relationship: "Father", photos: [photo(1)] },
    ]);
  });

  it.each([
    ["consent_required", "Record the Visitor's explicit consent."],
    ["date_of_birth_required", "Enter the date of birth."],
    ["date_of_birth_invalid", "Check the date of birth."],
    ["date_of_birth_mismatch", "This date of birth does not match the one on file."],
  ])("fr_011 nfr_003 shows a %s refusal on the consent step", async (code, message) => {
    stationApi({ [`POST ${SEARCH}`]: found(false), [`POST ${CHECK_IN}`]: refusal(code, message) });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());

    expect(await screen.findByText(message)).toBeInTheDocument();
    expect(birthDate()).toHaveValue(ADULT.date_of_birth);
    if (code !== "consent_required") {
      expect(birthDate()).toHaveFocus();
      expect(birthDate()).toHaveAccessibleDescription(message);
    }
    setBirthDate("1991-05-17");
    expect(screen.queryByText(message)).not.toBeInTheDocument();
  });

  it("fr_011 shows why each photo was rejected and retakes only those", async () => {
    const noFace = "No clear face found. Face the camera in good light and retake.";
    const small = "The face is too small. Move closer and retake.";
    const fetchMock = stationApi({
      [`POST ${SEARCH}`]: found(false),
      [`POST ${CHECK_IN}`]: inTurn(
        retake(
          { index: 0, code: "no_face", message: noFace },
          { index: 2, code: "face_too_small", message: small },
        ),
        DONE,
      ),
    });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    for (const n of [1, 2, 3]) {
      await take(user, `Take photo ${n}`);
      await screen.findByRole("img", { name: `Photo ${n}` });
    }
    await user.click(checkInButton());

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(`Photo 1: ${noFace}`);
    expect(alert).toHaveTextContent(`Photo 3: ${small}`);
    expect(alert).not.toHaveTextContent("Photo 2");
    expect(checkInButton()).toBeDisabled();

    // The third one first, by choice. Then the first rejected one left.
    await user.click(button("Choose photo 3 to retake"));
    await take(user, "Retake photo 3");
    await waitFor(() => expect(screen.getByRole("alert")).not.toHaveTextContent(small));
    await take(user, "Retake photo 1");
    await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    await user.click(checkInButton());

    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, CHECK_IN).at(-1).biometrics.photos).toEqual([photo(5), photo(2), photo(4)]);
  }, 10_000);

  it("fr_011 nfr_003 falls back to a check-in without biometrics after a rejected photo", async () => {
    const fetchMock = stationApi({
      [`POST ${SEARCH}`]: found(false),
      [`POST ${CHECK_IN}`]: inTurn(
        retake({ index: 0, code: "multiple_faces", message: "More than one face found." }),
        { status: 502 },
        DONE,
      ),
    });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());
    await screen.findByText(/More than one face found/);
    await user.click(button("Continue without biometrics"));

    // The answer got lost. The opt-in is off again, and the photo is gone.
    expect(await screen.findByText(/That didn't work/)).toBeInTheDocument();
    expect(no()).toBeChecked();
    expect(screen.queryByRole("img", { name: /^Photo 1/ })).not.toBeInTheDocument();
    await user.click(checkInButton());
    expect(await checkedIn()).toBeInTheDocument();
    const [first, ...others] = bodiesOf(fetchMock, CHECK_IN);
    expect(first.biometrics.photos).toHaveLength(1);
    expect(others).toEqual([
      { person_id: PERSON, ...VISIT },
      { person_id: PERSON, ...VISIT },
    ]);
  });

  it("fr_011 drops the photos when the Visitor takes consent back", async () => {
    stationApi({ [`POST ${SEARCH}`]: found(false) });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await screen.findByRole("img", { name: "Photo 1" });
    await user.click(button("Back"));
    await user.click(no());
    await user.click(yes());
    await user.click(button("Continue to photos"));
    expect(photoHeading()).toHaveFocus();
    expect(screen.queryByRole("img", { name: "Photo 1" })).not.toBeInTheDocument();
    expect(button("Take photo 1")).toBeInTheDocument();
  });

  it("fr_011 says when face enrollment is unavailable or the photo count is refused, and keeps the photos", async () => {
    stationApi({
      [`POST ${SEARCH}`]: found(false),
      [`POST ${CHECK_IN}`]: inTurn(
        refusal("photo_count_invalid", "Take 1 to 3 photos."),
        {
          status: 503,
          body: {
            error: "biometrics_unavailable",
            message: "Face enrollment is unavailable. Continue without biometrics.",
          },
        },
        DONE,
      ),
    });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());
    expect(await screen.findByText("Take 1 to 3 photos.")).toBeInTheDocument();
    await user.click(checkInButton());
    expect(await screen.findByText(/Face enrollment is unavailable/)).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Photo 1" })).toBeInTheDocument();
    await user.click(button("Continue without biometrics"));
    expect(await checkedIn()).toBeInTheDocument();
  });

  it("fr_012 returns to the form when the Visitor is enrolled already, and checks in without photos", async () => {
    const message = "This Visitor already has active biometrics. Check them in without new photos.";
    const fetchMock = stationApi({
      [`POST ${SEARCH}`]: found(false),
      [`POST ${CHECK_IN}`]: inTurn(conflict("biometrics_already_active", message), DONE),
    });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());

    expect(await screen.findByText(message)).toBeInTheDocument();
    expect(screen.getByLabelText("Pass No.")).toHaveValue("V-014");
    await user.click(checkInButton());
    expect(await checkedIn()).toBeInTheDocument();
    expect(bodiesOf(fetchMock, CHECK_IN).at(-1)).toEqual({ person_id: PERSON, ...VISIT });
  });

  it("fr_011 fr_012 nfr_004 keeps consent and photos in memory through a used pass and a duplicate warning", async () => {
    const message = "This pass is on another open visit.";
    const fetchMock = stationApi({
      [`POST ${SEARCH}`]: found(false),
      [`POST ${CHECK_IN}`]: inTurn(
        conflict("pass_no_in_use", message),
        DUPLICATE,
        { status: 502 },
        DUPLICATE,
        DONE,
      ),
    });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());

    expect(await screen.findByText(message)).toBeInTheDocument();
    const pass = screen.getByLabelText("Pass No.");
    await waitFor(() => expect(pass).toHaveFocus());
    expect(screen.getByRole("note")).toHaveTextContent("1 photo are kept");
    await user.clear(pass);
    await user.type(pass, "V-015");
    const resend = async () => {
      await user.click(button("Continue"));
      expect(screen.getByRole("img", { name: "Photo 1" })).toBeInTheDocument();
      await user.click(checkInButton());
    };
    await resend();

    const tick = () => screen.findByRole("checkbox", { name: "Record it anyway" });
    await user.click(await tick());
    await resend();
    // A lost answer needs a new confirmation, so the retry can't add a second visit unseen.
    expect(await screen.findByText(/That didn't work/)).toBeInTheDocument();
    await user.click(checkInButton());
    await user.click(await tick());
    await resend();
    expect(await checkedIn()).toBeInTheDocument();

    const sent = bodiesOf(fetchMock, CHECK_IN);
    expect(sent.map((body) => body.pass_no)).toEqual(["V-014", "V-015", "V-015", "V-015", "V-015"]);
    expect(sent.map((body) => body.confirm_duplicate)).toEqual([undefined, undefined, true, undefined, true]);
    for (const body of sent) {
      expect(body.biometrics).toEqual({ ...ADULT, photos: [photo(1)] });
    }
    expect(setItem).not.toHaveBeenCalled();
  }, 15_000);

  it("fr_011 fr_012 carries the opt-in to the existing profile of the same Visitor, but not to someone else", async () => {
    const other = visitorFixture({ person_id: "20000000-0000-4000-8000-000000000008", full_name: "Dan Reyes" });
    stationApi({
      [`POST ${SEARCH}`]: inTurn(NOBODY, { body: { matches: [other, visitorFixture()], truncated: false } }),
      [`POST ${REGISTER}`]: conflict("visitor_exists", "A Visitor with this name already exists.", {
        person_id: PERSON,
      }),
    });
    const user = await openDrawer();
    await newVisitorToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    await waitFor(() => expect(checkInButton()).toBeEnabled());
    await user.click(checkInButton());
    await user.click(await screen.findByRole("button", { name: "Use the existing Visitor" }));
    expect(await within(drawer()).findByText("Cara Reyes")).toBeInTheDocument();
    await user.click(button("Continue"));
    expect(screen.getByRole("img", { name: "Photo 1" })).toBeInTheDocument();

    await user.click(button("Back"));
    await user.click(button("Back"));
    await user.click(button("Back to search"));
    await user.type(screen.getByLabelText("Visitor name or contact number"), "Reyes{Enter}");
    await user.click(await screen.findByRole("button", { name: /Dan Reyes/ }));
    expect(screen.queryByRole("note")).not.toBeInTheDocument();
    await user.click(button("Continue"));
    expect(no()).toBeChecked();
  }, 10_000);

  it("fr_011 asks to try again when the camera gives no picture", async () => {
    vi.mocked(captureFrame).mockResolvedValueOnce(null);
    stationApi({ [`POST ${SEARCH}`]: found(false) });
    const user = await openDrawer();
    await returningToConsent(user);
    await agreeAsAdult(user);
    await take(user, "Take photo 1");
    expect(await screen.findByRole("alert")).toHaveTextContent("The camera gave no picture.");
    await take(user, "Take photo 1");
    expect(await screen.findByRole("img", { name: "Photo 1" })).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
});
