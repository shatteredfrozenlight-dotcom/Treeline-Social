//! Jobs: a listing that offers work instead of selling something.
//!
//! A job travels and lives exactly like a market listing (30 days, renew,
//! filled or taken down, carried from device to device), with these details
//! signed by the poster on top: what kind of work, how many people, the pay,
//! and an optional email to apply to. People apply outside Treeline (by
//! email or a message): no resumes, documents or money travel through it.

use ed25519_dalek::Signature;
use serde::{Deserialize, Serialize};

use crate::identity::verifying_key;
use crate::market::{Listing, ListingId, one_line};
use crate::{Error, Result};

const JOB_DOMAIN: &[u8] = b"treeline/job-details/v1";

pub const CATEGORY_MAX_CHARS: usize = 40;
pub const PAY_MAX_CHARS: usize = 80;
pub const PLACE_MAX_CHARS: usize = 60;
pub const WHEN_MAX_CHARS: usize = 60;
pub const EMAIL_MAX_CHARS: usize = 100;
pub const MAX_PEOPLE: u16 = 500;

/// What a job post adds to its listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobDetails {
    /// The listing these belong to.
    pub listing: ListingId,
    /// The poster's own words for the kind of work ("Landscaping").
    pub category: String,
    /// How many people they need.
    pub people: u16,
    /// What it pays: a wage, a range, a flat fee or other terms. Required
    /// (many places require job ads to give the expected pay or a range).
    pub pay: String,
    /// Where the work is, if they say.
    pub place: Option<String>,
    /// When: start date, hours, how long.
    pub when: Option<String>,
    /// An email address to apply to, if they want one.
    pub email: Option<String>,
}

/// A plain email address: something@somewhere.tld, nothing that could hide
/// a link or change how it looks.
pub fn email_ok(e: &str) -> bool {
    if e.len() > EMAIL_MAX_CHARS || !e.is_ascii() {
        return false;
    }
    let Some((user, host)) = e.split_once('@') else { return false };
    let user_ok = !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c)) && !user.starts_with('.') && !user.ends_with('.');
    let labels: Vec<&str> = host.split('.').collect();
    let host_ok = labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !l.starts_with('-') && !l.ends_with('-'))
        && labels.last().is_some_and(|t| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()));
    user_ok && host_ok
}

impl JobDetails {
    pub fn validate(&self) -> Result<()> {
        if !one_line(&self.category, CATEGORY_MAX_CHARS) {
            return Err(Error::Limit("give the kind of work in 1-40 characters"));
        }
        if self.people == 0 || self.people > MAX_PEOPLE {
            return Err(Error::Limit("say how many people you need (1-500)"));
        }
        if !one_line(&self.pay, PAY_MAX_CHARS) {
            return Err(Error::Limit("give the pay in 1-80 characters (\"$25/hour\", \"$300 flat fee\")"));
        }
        if self.place.as_deref().is_some_and(|p| !one_line(p, PLACE_MAX_CHARS)) {
            return Err(Error::Limit("give the place in 1-60 characters"));
        }
        if self.when.as_deref().is_some_and(|w| !one_line(w, WHEN_MAX_CHARS)) {
            return Err(Error::Limit("give when in 1-60 characters"));
        }
        if self.email.as_deref().is_some_and(|e| !email_ok(e)) {
            return Err(Error::Limit("that doesn't look like an email address"));
        }
        Ok(())
    }
}

/// A listing with its job details, as it travels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobListing {
    pub listing: Listing,
    pub job: JobDetails,
    /// The poster's signature over the job details.
    pub sig: Signature,
}

fn job_bytes(job: &JobDetails) -> Result<[u8; 32]> {
    let b = postcard::to_allocvec(job)?;
    Ok(crate::sha256(&[JOB_DOMAIN, &b]))
}

impl JobListing {
    /// Signs `job` (its listing id is filled in) to go with `listing`.
    pub fn sign(poster: &crate::identity::Identity, listing: Listing, mut job: JobDetails) -> Result<Self> {
        if listing.seller() != poster.id() {
            return Err(Error::Limit("only the poster can add job details"));
        }
        job.listing = listing.id();
        job.validate()?;
        let h = job_bytes(&job)?;
        Ok(JobListing { listing, job, sig: poster.sign(&h) })
    }

    pub fn verify(&self, pow_bits: u8) -> Result<()> {
        self.listing.verify(pow_bits)?;
        if self.job.listing != self.listing.id() {
            return Err(Error::Limit("the job belongs to another listing"));
        }
        self.job.validate()?;
        let h = job_bytes(&self.job)?;
        verifying_key(&self.listing.author.sign_pk)?.verify_strict(&h, &self.sig).map_err(|_| Error::BadSignature)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::identity::{Identity, KeyKind};
    use crate::market::ListingBody;

    pub fn job() -> JobDetails {
        JobDetails {
            listing: [0; 32],
            category: "Landscaping".into(),
            people: 2,
            pay: "$25/hour".into(),
            place: Some("Squamish".into()),
            when: Some("Saturdays in December".into()),
            email: Some("hiring@example.ca".into()),
        }
    }

    pub fn listing(s: &Identity) -> Listing {
        let body = ListingBody {
            title: "Yard cleanup crew".into(),
            text: "Raking, hauling and pruning. Gloves provided.".into(),
            price: "$25/hour".into(),
            photos: vec![],
            wallet: None,
            display_name: None,
            seller_keys: None,
        };
        Listing::create(s, body, 1_000, 4).unwrap()
    }

    #[test]
    fn job_details_sign_and_only_the_poster_can() {
        let s = Identity::generate(KeyKind::Human, 0);
        let j = JobListing::sign(&s, listing(&s), job()).unwrap();
        j.verify(4).unwrap();
        let mut bad = j.clone();
        bad.job.pay = "$250/hour".into();
        assert!(bad.verify(4).is_err(), "pay can't be changed on the way");
        let other = Identity::generate(KeyKind::Human, 0);
        assert!(JobListing::sign(&other, listing(&s), job()).is_err());
    }

    #[test]
    fn what_a_job_must_say() {
        let mut j = job();
        j.validate().unwrap();
        j.pay = "".into();
        assert!(j.validate().is_err(), "pay is required");
        let mut j = job();
        j.people = 0;
        assert!(j.validate().is_err());
        let mut j = job();
        j.category = "".into();
        assert!(j.validate().is_err());
        for bad in ["nope", "a@b", "a b@c.ca", "<x>@y.ca", "x@y.c0m", "x@-y.ca", "x@y..ca", "javascript:alert(1)@x.ca"] {
            let mut j = job();
            j.email = Some(bad.into());
            assert!(j.validate().is_err(), "{bad}");
        }
        for good in ["jo@example.ca", "jo.smith+jobs@mail.example.com"] {
            assert!(email_ok(good), "{good}");
        }
    }
}
